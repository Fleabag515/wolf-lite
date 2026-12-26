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

/// Has the WolfLite that runs already do it. False if there is none.
pub fn hand_over(port: u16, asked: &Asked) -> bool {
    // (Windows takes two seconds to say that nobody answers there. This is known at once.)
    if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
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
    fn the_dock_offers_new_windows() {
        let e = menu_entry("/home/me/.local/bin/wolf-shell");
        for line in ["Exec=/home/me/.local/bin/wolf-shell %u", "Exec=/home/me/.local/bin/wolf-shell --new-window", "Exec=/home/me/.local/bin/wolf-shell --private-window", "Actions=new-window;new-private-window;"] {
            assert!(e.lines().any(|l| l == line), "{line}");
        }
    }
}
