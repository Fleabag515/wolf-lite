//! LiteWolf as the browser in which links from other programs open. Asked for only by the button
//! on the Settings page, and always for the current user alone.

use std::sync::mpsc::Sender;
use wl_demo::DefaultBrowser;

/// Off the UI thread: it reads files or the registry.
pub fn answer(make: bool, reply: Sender<DefaultBrowser>) {
    std::thread::spawn(move || {
        let error = match make {
            true if crate::is_test_copy() => Some("This is a copy for tests.".into()),
            true => system::make().err(),
            false => None,
        };
        let _ = reply.send(DefaultBrowser { error, ..system::state() });
    });
}

/// By GIO, which is what xdg-open, GNOME and Cinnamon go by themselves when they open a link. It
/// writes the user's own mimeapps.list and keeps what else is in there. xdg-settings was the other
/// choice: it is a script that may not be installed, does something else on each desktop, and also
/// claims addresses that LiteWolf doesn't open (about:, and all that nobody knows). The one thing it
/// does more that counts is done here too: KDE's programs look at a setting of their own first.
#[cfg(target_os = "linux")]
mod system {
    use gtk::{gio, gio::prelude::*, glib};
    use std::path::{Path, PathBuf};
    use wl_demo::DefaultBrowser;

    const ENTRY: &str = "litewolf.desktop";
    /// The hidden one, for those who chose WolfLite (up to 0.4.3).
    const OLD_ENTRY: &str = "wolflite.desktop";
    const LINKS: [&str; 2] = ["x-scheme-handler/http", "x-scheme-handler/https"];
    const PAGES: &str = "text/html";

    pub fn state() -> DefaultBrowser {
        // (Who opens pages that are files in an editor still has LiteWolf as the browser.)
        let is = LINKS.iter().all(|kind| chosen(kind)) && kde::browser().is_none_or(|id| is_ours(&id));
        let instead = (!is && gio::DesktopAppInfo::new(ENTRY).is_none())
            .then_some("LiteWolf has to be installed for that: with the .deb, or with install.sh from the .tar.gz.");
        DefaultBrowser { is, instead, ..Default::default() }
    }

    pub fn make() -> Result<(), String> {
        let Some(app) = gio::DesktopAppInfo::new(ENTRY) else { return Ok(()) }; // (the state says what to do)
        for kind in LINKS.into_iter().chain([PAGES]) {
            app.set_as_default_for_type(kind).map_err(|e| format!("It could not be saved: {}", e.message()))?;
        }
        kde::choose(ENTRY);
        // A list for one desktop only, or one that an administrator made, goes before the user's.
        match LINKS.into_iter().chain([PAGES]).all(chosen) && state().is {
            true => Ok(()),
            false => Err("Your system did not accept it. Choose LiteWolf in the system's settings, under Default Apps.".into()),
        }
    }

    fn chosen(kind: &str) -> bool {
        gio::AppInfo::default_for_type(kind, false).and_then(|app| app.id()).is_some_and(|id| is_ours(&id))
    }

    /// The old entry may be a leftover that starts something else, or nothing.
    fn is_ours(id: &str) -> bool {
        let program = |id| gio::DesktopAppInfo::new(id).and_then(|app| real(&app.executable()));
        id == ENTRY || id == OLD_ENTRY && program(id).is_some_and(|old| Some(&old) == program(ENTRY).as_ref() || wl_update::running_binary().is_ok_and(|exe| real(&exe) == Some(old)))
    }
    /// The file behind a name in PATH and behind links: wolf-shell is one to litewolf.
    fn real(program: &Path) -> Option<PathBuf> {
        glib::find_program_in_path(program)?.canonicalize().ok()
    }

    /// kdeglobals, [General] BrowserApplication. If it is empty, KDE goes by mimeapps.list as well.
    mod kde {
        pub fn browser() -> Option<String> {
            run("kreadconfig", &[])
        }
        pub fn choose(entry: &str) {
            run("kwriteconfig", &[entry]);
        }
        fn run(tool: &str, value: &[&str]) -> Option<String> {
            if !std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.split(':').any(|d| d == "KDE")) {
                return None;
            }
            let run = |version| std::process::Command::new(format!("{tool}{version}")).args(["--file", "kdeglobals", "--group", "General", "--key", "BrowserApplication"]).args(value).output();
            let said = run(6).or_else(|_| run(5)).ok()?;
            Some(String::from_utf8_lossy(&said.stdout).trim().to_string()).filter(|s| !s.is_empty())
        }
    }
}

/// A program may not make itself the default browser there. It can only say that it is one, and open
/// the page of Windows on which the user chooses it.
#[cfg(windows)]
mod system {
    use super::registry::{entries, COMMAND, ID};
    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::System::Registry::{RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ};
    use windows::Win32::UI::Shell::{SHChangeNotify, ShellExecuteW, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use wl_demo::DefaultBrowser;

    pub fn state() -> DefaultBrowser {
        let chosen = |scheme| read(&format!(r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\{scheme}\UserChoice"), "ProgId").is_some_and(|id| id == ID);
        DefaultBrowser { is: chosen("http") && chosen("https"), ..Default::default() }
    }

    pub fn make() -> Result<(), String> {
        register()?;
        let done = unsafe { ShellExecuteW(None, w!("open"), w!("ms-settings:defaultapps?registeredAppUser=LiteWolf"), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
        // (that is how it says so)
        if done.0 as usize > 32 { Ok(()) } else { Err("The settings of Windows did not open. Choose LiteWolf there, under Apps > Default apps.".into()) }
    }

    /// Once registered, it is this .exe that opens, like the one in the Start menu.
    pub fn refresh() -> Result<(), String> {
        if read(COMMAND, "").is_some() { register() } else { Ok(()) }
    }

    fn register() -> Result<(), String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut changed = false;
        for (key, name, value) in entries(&exe.to_string_lossy()) {
            if read(&key, name).as_ref() == Some(&value) {
                continue;
            }
            let wide: Vec<u16> = value.encode_utf16().chain([0]).collect();
            unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(&key), &HSTRING::from(name), REG_SZ.0, Some(wide.as_ptr().cast()), wide.len() as u32 * 2) }
                .ok()
                .map_err(|e| format!("It could not be saved: {}", e.message()))?;
            changed = true;
        }
        if changed {
            unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
        }
        Ok(())
    }

    fn read(key: &str, name: &str) -> Option<String> {
        let (mut buf, mut len) = ([0u16; 2048], 4096u32);
        let got = unsafe { RegGetValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(name), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut len)) };
        got.is_ok().then(|| String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(0)]))
    }
}
#[cfg(windows)]
pub use system::refresh;

#[cfg(not(any(windows, target_os = "linux")))]
mod system {
    pub fn state() -> wl_demo::DefaultBrowser {
        wl_demo::DefaultBrowser { instead: Some("Choose LiteWolf in the system's settings."), ..Default::default() }
    }
    pub fn make() -> Result<(), String> {
        Ok(())
    }
}

/// What tells Windows that LiteWolf is a browser. uninstall.ps1 (in install.ps1) removes these keys.
#[cfg(any(windows, test))]
mod registry {
    /// The kind of thing that LiteWolf opens, and the command for it.
    pub const ID: &str = "LiteWolfHTML";
    pub const COMMAND: &str = r"Software\Classes\LiteWolfHTML\shell\open\command";

    /// Below HKEY_CURRENT_USER: (key, name, value), for LiteWolf at `exe`.
    pub fn entries(exe: &str) -> Vec<(String, &'static str, String)> {
        let (class, client) = (format!(r"Software\Classes\{ID}"), r"Software\Clients\StartMenuInternet\LiteWolf".to_string());
        let can = format!(r"{client}\Capabilities");
        let icon = format!("{exe},0");
        let mut all = vec![
            (class.clone(), "", "LiteWolf page".into()),
            (class.clone(), "URL Protocol", String::new()),
            (format!(r"{class}\DefaultIcon"), "", icon.clone()),
            (COMMAND.into(), "", format!("\"{exe}\" {} \"%1\"", crate::launch::LINK)),
            (client.clone(), "", "LiteWolf".into()),
            (format!(r"{client}\DefaultIcon"), "", icon.clone()),
            (format!(r"{client}\shell\open\command"), "", format!("\"{exe}\"")),
            (can.clone(), "ApplicationName", "LiteWolf".into()),
            (can.clone(), "ApplicationDescription", "A small private browser".into()),
            (can.clone(), "ApplicationIcon", icon),
        ];
        all.extend(["http", "https"].map(|scheme| (format!(r"{can}\URLAssociations"), scheme, ID.into())));
        all.extend([".htm", ".html"].map(|end| (format!(r"{can}\FileAssociations"), end, ID.into())));
        // (last, as it makes the rest count)
        all.push((r"Software\RegisteredApplications".into(), "LiteWolf", can));
        all
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn windows_is_told_what_litewolf_opens() {
            let all = entries(r"C:\Me & you\LiteWolf.exe");
            let value = |key: &str, name: &str| all.iter().find(|(k, n, _)| k == key && *n == name).map(|(_, _, v)| v.as_str());
            assert_eq!(value(COMMAND, ""), Some(r#""C:\Me & you\LiteWolf.exe" --link "%1""#));
            let can = value(r"Software\RegisteredApplications", "LiteWolf").unwrap();
            for (key, name) in [("URLAssociations", "http"), ("URLAssociations", "https"), ("FileAssociations", ".htm"), ("FileAssociations", ".html")] {
                assert_eq!(value(&format!(r"{can}\{key}"), name), Some(ID), "{name}");
            }
        }

        #[test]
        fn uninstalling_removes_each_of_them() {
            let script = include_str!("../../../packaging/windows/install.ps1");
            for (key, name, _) in entries("x") {
                let named = if name == "LiteWolf" { script.contains(&format!("'HKCU:\\{key}' -Name LiteWolf")) } else { [r"Software\Classes\LiteWolfHTML", r"Software\Clients\StartMenuInternet\LiteWolf"].iter().any(|k| key.starts_with(k) && script.contains(&format!("'HKCU:\\{k}'"))) };
                assert!(named, "{key} {name}");
            }
        }
    }
}
