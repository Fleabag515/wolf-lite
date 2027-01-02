//! Starting LiteWolf: from the Start menu, the dock, the taskbar's or the dock's menu (right
//! click), or by a link in another program. If it runs already, that LiteWolf opens the
//! window or tab, and this one ends.
//!
//!     litewolf [--new-window | --private-window] [ADDRESS]
//!     litewolf --link ADDRESS

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use wl_channel::{Command, Entered, Held, Listener, Name, Serving, Which};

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
    let url = args.iter().skip(1).find_map(|a| Some(a).filter(web).cloned().or_else(|| file_page(a)));
    Asked { private: args.iter().any(|a| a == "--private-window"), url }
}

/// The address of a page that is a file on this computer, given as its address or its path.
fn file_page(arg: &str) -> Option<String> {
    let as_address = arg.get(..5).is_some_and(|s| s.eq_ignore_ascii_case("file:"));
    let url = if as_address { url::Url::parse(arg).ok()? } else { url::Url::from_file_path(arg).ok()? };
    Some(url.to_string()).filter(|u| wl_demo::is_file_page(u))
}

/// What comes before an address that another program had Windows open (default_browser.rs).
pub const LINK: &str = "--link";

/// Windows puts such an address into the command line as it is. One with a quotation mark in it ends
/// there, and the rest would be options of its choice. So after this flag only an address counts.
pub fn only_the_link(mut args: Vec<String>) -> Vec<String> {
    if args.get(1).is_some_and(|a| a == LINK) {
        args.remove(1);
        args.truncate(2);
        let url = asked(&args).url;
        args.truncate(1);
        args.extend(url);
    }
    args
}

/// The LiteWolf of this data folder, or of the port that was asked for.
pub fn which() -> Which {
    Which::new(&wl_demo::data_dir(), port::asked_for())
}

pub enum Start {
    /// This one runs now: where its pages are served, and what keeps a second
    /// one away from the same data. That is only missing if it was left to the port.
    Runs(port::Served, Option<Held>),
    /// A LiteWolf runs already and has done what this one was started for.
    HandedOver,
}

/// This one could not have the lock, so that others may not know that it runs.
static NO_LOCK: AtomicBool = AtomicBool::new(false);

pub fn start(asked: &Asked) -> io::Result<Start> {
    let_it_come_to_the_front();
    let channel = match which().enter(&Command::Open { url: asked.url.clone(), private: asked.private }) {
        Entered::Done(_) => return Ok(Start::HandedOver),
        // (without a channel it still has the lock, and a second one says that it can't reach it)
        Entered::First(held, missing) => {
            if let Some(what) = missing {
                eprintln!("LiteWolf: {what}");
            }
            NO_LOCK.store(!held.has_lock(), Ordering::SeqCst);
            Some(held)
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
        Entered::TooLong => return Err(port::TOO_LONG.into()),
    };
    #[cfg(target_os = "linux")]
    return Ok(if port::older::takes_over(|p| hand_over(p, asked)) { Start::HandedOver } else { Start::Runs(port::Served, channel) });
    #[cfg(not(target_os = "linux"))]
    {
        // Without the lock, one that has a port and gives no answer may be the LiteWolf of this
        // data folder. Two there do harm, so that isn't left to chance.
        let silent = std::cell::Cell::new(None);
        let claimed = port::claim(|p| {
            let since = std::time::Instant::now();
            let done = hand_over(p, asked);
            if !done && NO_LOCK.load(Ordering::SeqCst) && (since.elapsed() >= PATIENCE || is_litewolf(p)) {
                silent.set(Some(p));
            }
            done
        });
        match (claimed, silent.get()) {
            (Ok(port::Claim::HandedOver), _) => Ok(Start::HandedOver),
            (_, Some(p)) => Err(io::Error::new(port::HANGS, format!("no answer on port {p}"))),
            (claimed, None) => claimed.map(|c| match c {
                port::Claim::HandedOver => Start::HandedOver,
                port::Claim::Ours(l) => Start::Runs(l, channel),
            }),
        }
    }
}

/// The lock could not be had when this one started, perhaps because another program (one
/// that looks for viruses, or makes a backup) had the file open just then. As soon as it can be,
/// this is the LiteWolf that others find. `has_channel`: that part it has already.
pub fn get_the_lock_later(server: wl_demo::ServerHandle, has_channel: bool) {
    if !NO_LOCK.load(Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        for _ in 0..600 {
            std::thread::sleep(Duration::from_secs(1));
            let Some((held, missing)) = which().be_first(has_channel) else { continue };
            if let Some(what) = missing {
                eprintln!("LiteWolf: {what}");
            }
            if let Some(l) = held.until_the_end() {
                std::mem::forget(serve(which().name, l, server));
            }
            return;
        }
    });
}

/// After an update: waits until the LiteWolf that it replaced has ended. False if it doesn't.
/// It may still answer, but nothing is to be handed over to it: that would end with it.
/// `same`: it is no update, so the one that ends says that it is the same version.
pub fn the_replaced_one_ends(same: bool) -> bool {
    // (another program on that port is nothing to wait for)
    #[cfg(target_os = "linux")]
    let its_port = port::older::port_in_use(is_litewolf);
    #[cfg(target_os = "linux")]
    let its_port_is_free = || port::older::has_ended(its_port);
    #[cfg(not(target_os = "linux"))]
    use port::first_choice_is_free as its_port_is_free;
    // Its lock (an older version has none) and its port come free when it has ended, its web
    // engine a moment later: until then the engine refuses to start in the same data folder if
    // the new version starts it any differently.
    let engine = wl_demo::data_dir().join("webview").join("EBWebView").join("lockfile");
    let old = which();
    let since = Instant::now();
    loop {
        let ended = old.has_ended();
        if ended && its_port_is_free() && !engine.exists() {
            return true;
        }
        // The port may be another program's or another user's, and a crash leaves the engine's file behind.
        if ended && since.elapsed() >= Duration::from_secs(15) && !(port::is_this_users(port::first_choice()) && is_litewolf(port::first_choice())) {
            return true;
        }
        // Somebody started the new version in the meantime. That one is not about to end.
        if !ended && !(same && since.elapsed() < Duration::from_secs(20)) && old.ask(&Command::Ping, Duration::from_secs(1)).is_ok_and(|a| a["wolflite"] == wl_demo::APP_VERSION) {
            return true;
        }
        if since.elapsed() >= Duration::from_secs(45) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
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

/// How long a LiteWolf that is asked by its port may take to answer.
const PATIENCE: Duration = Duration::from_secs(5);
/// How long whoever has a port may take to say what it is. Until then no window is there.
const TO_SAY: Duration = Duration::from_secs(if cfg!(target_os = "linux") { 1 } else { 5 });

/// Is it a LiteWolf that has this port? Asked in a way that every version understands, that
/// changes nothing, and that tells another program nothing about you.
fn is_litewolf(port: u16) -> bool {
    let answer = wl_net::get(&format!("http://127.0.0.1:{port}/api/update")).timeout(TO_SAY).call();
    let Some(a) = answer.ok().and_then(|a| a.into_string().ok()).and_then(|a| serde_json::from_str::<serde_json::Value>(&a).ok()) else { return false };
    a["current"].is_string() && ["available", "checked_at", "progress"].iter().all(|k| a.get(k).is_some())
}

/// The same for a LiteWolf from before there was a channel: has the one that runs on this port do it. False if it is another program's.
fn hand_over(port: u16, asked: &Asked) -> bool {
    if !is_litewolf(port) {
        return false;
    }
    let url: String = asked.url.iter().flat_map(|u| u.bytes()).map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    let answer = wl_net::get(&format!("http://127.0.0.1:{port}/api/window/start?private={}&url={url}", asked.private as u8)).timeout(PATIENCE).call();
    answer.ok().and_then(|a| a.into_string().ok()).is_some_and(|a| a.contains("\"wolflite\""))
}

/// Linux: the dock and the app menu know LiteWolf by a file and its icon. Those that install.sh
/// put into your home folder are kept up to date here, because an update only replaces the program.
#[cfg(target_os = "linux")]
pub fn refresh_menu_entry() {
    if let (Some(home), Ok(exe)) = (std::env::var_os("HOME"), wl_update::running_binary()) {
        let share = std::path::PathBuf::from(home).join(".local/share");
        if refresh_entries(&share, &exe.to_string_lossy()) {
            let _ = std::process::Command::new("update-desktop-database").arg(share.join("applications")).stderr(std::process::Stdio::null()).spawn();
        }
    }
    move_pin();
}
/// True if a menu entry was changed. Up to 0.4.3 it was called wolflite.desktop, and so
/// that one is hidden now, but goes on working where you picked it.
#[cfg(any(target_os = "linux", test))]
fn refresh_entries(share: &std::path::Path, exe: &str) -> bool {
    let dir = share.join("applications");
    let (file, old) = (dir.join("litewolf.desktop"), dir.join("wolflite.desktop"));
    let now = [&file, &old].map(|f| std::fs::read_to_string(f).ok());
    let mine = |text: &String| text.lines().any(|l| l.strip_prefix("Exec=").is_some_and(|e| e == exe || e.starts_with(&format!("{exe} "))));
    if !now.iter().flatten().any(mine) {
        return false;
    }
    refresh_icon(share);
    let put = |file, now: &Option<String>, want: String| now.as_ref() != Some(&want) && wl_demo::write_atomic(file, want.as_bytes()).is_ok();
    let changed = put(&file, &now[0], menu_entry(exe));
    // (the old one is only hidden once the new one is there)
    (now[1].as_ref().is_some_and(mine) && file.exists() && put(&old, &now[1], old_menu_entry(exe))) || changed
}
/// The icon where install.sh puts it. If it can't be written, the old one stays.
#[cfg(any(target_os = "linux", test))]
fn refresh_icon(share: &std::path::Path) {
    let theme = share.join("icons/hicolor");
    let (file, old) = (theme.join("scalable/apps/litewolf.svg"), theme.join("scalable/apps/wolflite.svg"));
    let want = include_bytes!("../../../docs/brand/litewolf-icon.svg");
    if (file.exists() || old.exists()) && !std::fs::read(&file).is_ok_and(|now| now == want) && wl_demo::write_atomic(&file, want).is_ok() {
        let _ = std::fs::remove_file(old);
        // Desktops look for changed icons only if the theme's folder has a new date.
        let _ = std::fs::File::open(theme).and_then(|d| d.set_modified(std::time::SystemTime::now()));
    }
}
#[cfg(any(target_os = "linux", test))]
fn menu_entry(exe: &str) -> String {
    include_str!("../../../packaging/linux/litewolf.desktop").replace("\r\n", "\n").replace("Exec=litewolf", &format!("Exec={exe}"))
}
#[cfg(any(target_os = "linux", test))]
fn old_menu_entry(exe: &str) -> String {
    include_str!("../../../packaging/linux/wolflite.desktop").replace("\r\n", "\n").replace("Exec=litewolf", &format!("Exec={exe}"))
}

/// GNOME leaves out a pinned icon whose entry is hidden. So the one in its dock that goes by the
/// old name gets the new one, in the same place. (Others start what they find under that name.)
#[cfg(target_os = "linux")]
fn move_pin() {
    use gtk::{gio, gio::prelude::*};
    const SHELL: &str = "org.gnome.shell";
    let there = gio::SettingsSchemaSource::default().and_then(|s| s.lookup(SHELL, true)).is_some_and(|s| s.has_key("favorite-apps"));
    if !there || gio::DesktopAppInfo::new("litewolf.desktop").is_none() {
        return;
    }
    let settings = gio::Settings::new(SHELL);
    let now: Vec<String> = settings.strv("favorite-apps").iter().map(|s| s.to_string()).collect();
    if let Some(new) = with_new_pin(&now) {
        let _ = settings.set_strv("favorite-apps", new.as_slice());
        gio::Settings::sync();
    }
}
#[cfg(any(target_os = "linux", test))]
fn with_new_pin(now: &[String]) -> Option<Vec<&str>> {
    let (old, new) = ("wolflite.desktop", "litewolf.desktop");
    let has = |name: &str| now.iter().any(|n| n == name);
    (has(old) && !has(new)).then(|| now.iter().map(|n| if n == old { new } else { n.as_str() }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_litewolf_is_started_with() {
        let ask = |a: &[&str]| asked(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(ask(&["wolf-shell"]), Asked::default());
        assert_eq!(ask(&["wolf-shell", "--new-window"]), Asked::default());
        assert_eq!(ask(&["w", "--private-window", "https://a.test/?b"]), Asked { private: true, url: Some("https://a.test/?b".into()) });
        for bad in ["file:///etc/passwd", "javascript:alert(1)", "http://a.test/ --tor", "chrome-extension://abc/x.html"] {
            assert_eq!(ask(&["w", bad]).url, None, "{bad}");
        }
    }

    #[test]
    fn a_page_on_this_computer_is_opened_and_no_other_file() {
        let ask = |a: &str| asked(&["w".to_string(), a.to_string()]).url;
        let (path, url) = if cfg!(windows) { (r"C:\my files\a.html", "file:///C:/my%20files/a.html") } else { ("/my files/a.html", "file:///my%20files/a.html") };
        assert_eq!((ask(path).as_deref(), ask(url).as_deref()), (Some(url), Some(url)));
        // (it stays on this computer)
        assert_eq!(ask("file:////evil.test/a.html").as_deref(), Some("file:///evil.test/a.html"));
        for no in ["a.html", "/etc/passwd", "file:///etc/passwd", "file://evil.test/a.html", r"\\evil.test\a\a.html", "file:///a.html.sh", "--private"] {
            assert_eq!(ask(no), None, "{no}");
        }
    }

    #[test]
    fn a_link_brings_no_options_along() {
        let only = |a: &[&str]| only_the_link(a.iter().map(|s| s.to_string()).collect());
        assert_eq!(only(&["w", "--link", "https://a.test/?b"]), ["w", "https://a.test/?b"]);
        assert_eq!(only(&["w", "--link", "https://a.test/", "--forget", "0", "https://b.test/"]), ["w", "https://a.test/"]);
        for no in ["--forget", "javascript:alert(1)", ""] {
            assert_eq!(only(&["w", "--link", no, "https://b.test/"]), ["w"], "{no}");
        }
        assert_eq!(only(&["w", "--new-window"]), ["w", "--new-window"]);
        assert_eq!(only(&["w"]), ["w"]);
    }

    #[test]
    fn only_a_litewolf_is_told_what_to_open() {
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

        let dir = std::env::temp_dir().join(format!("litewolf-shell-test-{}", std::process::id()));
        std::env::set_var("WOLFLITE_DATA_DIR", &dir);
        let server = wl_demo::serve(std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap(), None, false).unwrap();
        assert!(hand_over(server.port, &ask));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_old_menu_icon_is_replaced() {
        let share = std::env::temp_dir().join(format!("litewolf-icon-test-{}", std::process::id()));
        let apps = share.join("icons/hicolor/scalable/apps");
        let (file, old) = (apps.join("litewolf.svg"), apps.join("wolflite.svg"));
        let ours = include_bytes!("../../../docs/brand/litewolf-icon.svg");
        // Not installed by install.sh: nothing is put there.
        refresh_icon(&share);
        assert!(!share.exists());
        std::fs::create_dir_all(&apps).unwrap();
        refresh_icon(&share);
        assert!(!file.exists());

        std::fs::write(&file, "<svg>old</svg>").unwrap();
        refresh_icon(&share);
        assert_eq!(std::fs::read(&file).unwrap(), ours);
        // As 0.4.3 has it.
        std::fs::rename(&file, &old).unwrap();
        refresh_icon(&share);
        assert!(std::fs::read(&file).unwrap() == ours && !old.exists());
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
    fn a_menu_entry_with_the_old_name_makes_room_for_the_new_one() {
        let dir = std::env::temp_dir().join(format!("litewolf-shell-test-{}", std::process::id()));
        std::env::set_var("WOLFLITE_DATA_DIR", &dir);
        let share = std::env::temp_dir().join(format!("litewolf-entry-test-{}", std::process::id()));
        let apps = share.join("applications");
        std::fs::create_dir_all(&apps).unwrap();
        let (file, old, exe) = (apps.join("litewolf.desktop"), apps.join("wolflite.desktop"), "/home/me/.local/bin/wolf-shell");
        assert!(!refresh_entries(&share, exe) && !file.exists(), "it wasn't installed that way");
        std::fs::write(&old, "[Desktop Entry]\nName=WolfLite\nExec=/opt/other/wolf-shell %u\n").unwrap();
        assert!(!refresh_entries(&share, exe) && !file.exists(), "that of another copy");
        std::fs::write(&old, format!("[Desktop Entry]\nName=WolfLite\nExec={exe} %u\n")).unwrap();
        assert!(refresh_entries(&share, exe));
        let text = |f| std::fs::read_to_string(f).unwrap();
        assert_eq!((text(&file), text(&old)), (menu_entry(exe), old_menu_entry(exe)));
        assert!(text(&old).contains("NoDisplay=true") && text(&old).contains(&format!("Exec={exe} %u")) && !text(&file).contains("NoDisplay"));
        assert!(!refresh_entries(&share, exe), "once");
        let _ = std::fs::remove_dir_all(share);
    }

    #[test]
    fn a_pinned_icon_stays_where_it_is_under_the_new_name() {
        let pins = |all: &[&str]| all.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(with_new_pin(&pins(&["a.desktop", "wolflite.desktop", "b.desktop"])), Some(vec!["a.desktop", "litewolf.desktop", "b.desktop"]));
        assert_eq!(with_new_pin(&pins(&["a.desktop"])), None);
        assert_eq!(with_new_pin(&pins(&["wolflite.desktop", "litewolf.desktop"])), None);
    }

    #[test]
    fn the_dock_offers_new_windows() {
        let e = menu_entry("/home/me/.local/bin/wolf-shell");
        for line in ["Exec=/home/me/.local/bin/wolf-shell %u", "Exec=/home/me/.local/bin/wolf-shell --new-window", "Exec=/home/me/.local/bin/wolf-shell --private-window", "Actions=new-window;new-private-window;"] {
            assert!(e.lines().any(|l| l == line), "{line}");
        }
    }
}
