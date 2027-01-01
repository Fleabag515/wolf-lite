//! Windows: a per-user Start menu shortcut, so LiteWolf shows up when you press the
//! Windows key and type its name. LiteWolf ships as a single .exe without an
//! installer, so the app adds the shortcut itself (in your own Start menu folder, no
//! admin needed) and keeps it pointing at the .exe you last ran. Settings has a
//! switch that removes it.
use std::path::{Path, PathBuf};
use windows::core::{Interface, HSTRING};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

const NAME: &str = "LiteWolf.lnk";
/// Up to 0.4.3.
const OLD_NAME: &str = "WolfLite.lnk";

fn start_menu() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(appdata).join(r"Microsoft\Windows\Start Menu\Programs"))
}

/// Make the shortcut exist and point at this .exe (`on`), or remove it.
pub fn sync(on: bool) -> Result<(), String> {
    let menu = start_menu().ok_or("APPDATA is not set")?;
    let (lnk, old) = (menu.join(NAME), menu.join(OLD_NAME));
    let remove = |lnk: &Path| match std::fs::remove_file(lnk) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("could not remove {}: {e}", lnk.display())),
        _ => Ok(()),
    };
    if !on {
        return remove(&old).and(remove(&lnk));
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    // S_FALSE when this thread already has COM: fine either way.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    unsafe { write_if_needed(&lnk, &exe) }.map_err(|e| format!("could not write {}: {e}", lnk.display()))?;
    remove(&old)
}

/// What install.ps1 of WolfLite (up to 0.4.3) made for this program, which has updated itself
/// since: the shortcut on the desktop, the entry in Settings > Apps, and the script that this
/// starts to uninstall it, which has to know the new names.
pub fn rename_what_was_installed() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("no folder")?;
    let script = dir.join("uninstall.ps1");
    let Some(new) = uninstaller().filter(|new| std::fs::read_to_string(&script).is_ok_and(|now| now.contains("WolfLite") && now.replace("\r\n", "\n") != new.replace("\r\n", "\n"))) else { return Ok(()) };
    std::fs::write(&script, new).map_err(|e| format!("{}: {e}", script.display()))?;
    unsafe { name_in_settings(dir) };
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    if let Some(desktop) = unsafe { desktop() } {
        let (lnk, old) = (desktop.join(NAME), desktop.join(OLD_NAME));
        if unsafe { target(&old) }.is_ok_and(|t| same_path(&t, &exe)) {
            unsafe { write_if_needed(&lnk, &exe) }.map_err(|e| format!("could not write {}: {e}", lnk.display()))?;
            let _ = std::fs::remove_file(old);
        }
    }
    Ok(())
}
/// As install.ps1 has it, which is the only place where it is written down.
fn uninstaller() -> Option<String> {
    let all = include_str!("../../../packaging/windows/install.ps1").replace("\r\n", "\n");
    Some(all.split_once("\n@'\n")?.1.split_once("\n'@\n")?.0.replace('\n', "\r\n") + "\r\n")
}
/// The entry keeps its key, so that there is one and not two.
unsafe fn name_in_settings(dir: &Path) {
    use windows::core::w;
    use windows::Win32::System::Registry::{RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ};
    let key = w!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\WolfLite");
    let (mut buf, mut len) = ([0u16; 1024], 2048u32);
    let got = RegGetValueW(HKEY_CURRENT_USER, key, w!("InstallLocation"), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut len));
    let end = buf.iter().position(|&c| c == 0).unwrap_or(0);
    if got.is_ok() && same_path(&String::from_utf16_lossy(&buf[..end]), dir) {
        let name: Vec<u16> = "LiteWolf\0".encode_utf16().collect();
        for value in [w!("DisplayName"), w!("Publisher")] {
            let _ = RegSetKeyValueW(HKEY_CURRENT_USER, key, value, REG_SZ.0, Some(name.as_ptr().cast()), name.len() as u32 * 2);
        }
    }
}
unsafe fn desktop() -> Option<PathBuf> {
    use windows::Win32::UI::Shell::{FOLDERID_Desktop, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    let path = SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None).ok()?;
    let found = path.to_string().ok().map(PathBuf::from);
    windows::Win32::System::Com::CoTaskMemFree(Some(path.0 as *const _));
    found
}
/// Where a shortcut leads.
unsafe fn target(lnk: &Path) -> windows::core::Result<String> {
    let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
    let file: IPersistFile = link.cast()?;
    file.Load(&HSTRING::from(lnk.as_os_str()), STGM_READ)?;
    let mut buf = [0u16; 1024];
    link.GetPath(&mut buf, std::ptr::null_mut(), 0)?;
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Ok(String::from_utf16_lossy(&buf[..end]))
}

fn same_path(a: &str, b: &Path) -> bool {
    a.eq_ignore_ascii_case(&b.to_string_lossy())
}

unsafe fn write_if_needed(lnk: &Path, exe: &Path) -> windows::core::Result<()> {
    // Already there and pointing here? Leave it alone (no needless Start menu churn).
    if lnk.exists() && target(lnk).is_ok_and(|t| same_path(&t, exe)) {
        return Ok(());
    }
    let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
    link.SetPath(&HSTRING::from(exe.as_os_str()))?;
    if let Some(dir) = exe.parent() {
        link.SetWorkingDirectory(&HSTRING::from(dir.as_os_str()))?;
    }
    link.SetDescription(&HSTRING::from("LiteWolf, a small private browser"))?;
    link.SetIconLocation(&HSTRING::from(exe.as_os_str()), 0)?;
    if let Some(dir) = lnk.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let file: IPersistFile = link.cast()?;
    file.Save(&HSTRING::from(lnk.as_os_str()), true)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_uninstaller_is_found_in_the_installer() {
        let u = super::uninstaller().unwrap();
        assert!(u.starts_with("# Removes LiteWolf") && u.trim_end().ends_with('}') && u.contains("param([switch]$Quiet)") && !u.contains("'@"), "{u}");
    }
}
