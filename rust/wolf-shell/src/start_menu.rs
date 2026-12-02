//! Windows: a per-user Start menu shortcut, so WolfLite shows up when you press the
//! Windows key and type its name. WolfLite ships as a single .exe without an
//! installer, so the app adds the shortcut itself (in your own Start menu folder, no
//! admin needed) and keeps it pointing at the .exe you last ran. Settings has a
//! switch that removes it.
use std::path::{Path, PathBuf};
use windows::core::{Interface, HSTRING};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

pub fn shortcut_path() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(appdata).join(r"Microsoft\Windows\Start Menu\Programs\WolfLite.lnk"))
}

/// Make the shortcut exist and point at this .exe (`on`), or remove it.
pub fn sync(on: bool) -> Result<(), String> {
    let lnk = shortcut_path().ok_or("APPDATA is not set")?;
    if !on {
        return match std::fs::remove_file(&lnk) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("could not remove {}: {e}", lnk.display())),
        };
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    // S_FALSE when this thread already has COM: fine either way.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    unsafe { write_if_needed(&lnk, &exe) }.map_err(|e| format!("could not write {}: {e}", lnk.display()))
}

fn same_path(a: &str, b: &Path) -> bool {
    a.eq_ignore_ascii_case(&b.to_string_lossy())
}

unsafe fn write_if_needed(lnk: &Path, exe: &Path) -> windows::core::Result<()> {
    // Already there and pointing here? Leave it alone (no needless Start menu churn).
    if lnk.exists() {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let file: IPersistFile = link.cast()?;
        if file.Load(&HSTRING::from(lnk.as_os_str()), STGM_READ).is_ok() {
            let mut buf = [0u16; 1024];
            if link.GetPath(&mut buf, std::ptr::null_mut(), 0).is_ok() {
                let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                if same_path(&String::from_utf16_lossy(&buf[..end]), exe) {
                    return Ok(());
                }
            }
        }
    }
    let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
    link.SetPath(&HSTRING::from(exe.as_os_str()))?;
    if let Some(dir) = exe.parent() {
        link.SetWorkingDirectory(&HSTRING::from(dir.as_os_str()))?;
    }
    link.SetDescription(&HSTRING::from("WolfLite, a small private browser"))?;
    link.SetIconLocation(&HSTRING::from(exe.as_os_str()), 0)?;
    if let Some(dir) = lnk.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let file: IPersistFile = link.cast()?;
    file.Save(&HSTRING::from(lnk.as_os_str()), true)
}
