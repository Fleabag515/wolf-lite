//! Starting WolfLite: from the Start menu, the dock, the taskbar's or the dock's menu (right
//! click), or by a link in another program. If it runs already, that WolfLite opens the
//! window or tab, and this one ends.
//!
//!     wolf-shell [--new-window | --private-window] [ADDRESS]

use std::time::Duration;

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
    Asked { private: args.iter().any(|a| a == "--private-window"), url: args.iter().find(web).cloned() }
}

/// Is it a WolfLite that has this port? Asked in a way that every version understands, that
/// changes nothing, and that tells another program nothing about you.
fn is_wolflite(port: u16) -> bool {
    let answer = wl_net::get(&format!("http://127.0.0.1:{port}/api/update")).timeout(Duration::from_secs(5)).call();
    let Some(a) = answer.ok().and_then(|a| a.into_string().ok()).and_then(|a| serde_json::from_str::<serde_json::Value>(&a).ok()) else { return false };
    a["current"].is_string() && ["available", "checked_at", "progress"].iter().all(|k| a.get(k).is_some())
}

/// Has the WolfLite that runs on this port do it. False if it is another program's.
pub fn hand_over(port: u16, asked: &Asked) -> bool {
    if !is_wolflite(port) {
        return false;
    }
    #[cfg(windows)]
    {
        // Only a program that was just started may come to the front, and may pass that on.
        use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};
        let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    }
    let url: String = asked.url.iter().flat_map(|u| u.bytes()).map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    let answer = wl_net::get(&format!("http://127.0.0.1:{port}/api/window/start?private={}&url={url}", asked.private as u8)).timeout(Duration::from_secs(5)).call();
    answer.ok().and_then(|a| a.into_string().ok()).is_some_and(|a| a.contains("\"wolflite\""))
}

/// Linux: the dock and the app menu know WolfLite by a file. One that install.sh put into your
/// home folder is kept up to date here, because an update only replaces the program.
#[cfg(target_os = "linux")]
pub fn refresh_menu_entry() {
    let Some(home) = std::env::var_os("HOME") else { return };
    let dir = std::path::PathBuf::from(home).join(".local/share/applications");
    let file = dir.join("wolflite.desktop");
    let (Ok(now), Ok(exe)) = (std::fs::read_to_string(&file), wl_update::running_binary()) else { return };
    let exe = exe.to_string_lossy();
    let mine = |l: &str| l.strip_prefix("Exec=").is_some_and(|e| e == exe || e.starts_with(&format!("{exe} ")));
    let want = menu_entry(&exe);
    if now.lines().any(mine) && now != want && wl_demo::write_atomic(&file, want.as_bytes()).is_ok() {
        let _ = std::process::Command::new("update-desktop-database").arg(dir).stderr(std::process::Stdio::null()).spawn();
    }
}
#[cfg(any(target_os = "linux", test))]
fn menu_entry(exe: &str) -> String {
    include_str!("../../../packaging/linux/wolflite.desktop").replace("\r\n", "\n").replace("Exec=wolf-shell", &format!("Exec={exe}"))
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
    fn the_dock_offers_new_windows() {
        let e = menu_entry("/home/me/.local/bin/wolf-shell");
        for line in ["Exec=/home/me/.local/bin/wolf-shell %u", "Exec=/home/me/.local/bin/wolf-shell --new-window", "Exec=/home/me/.local/bin/wolf-shell --private-window", "Actions=new-window;new-private-window;"] {
            assert!(e.lines().any(|l| l == line), "{line}");
        }
    }
}
