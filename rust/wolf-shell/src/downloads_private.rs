//! Files you save from a private window stay, but not the address they came from: the web engine
//! writes that into the file's own notes, where it would tell which sites were open there.
//!
//! Windows: a second stream of the file, `Zone.Identifier`. It also says that the file is from the
//! internet, so that Windows warns before it is opened: that stays. Linux: extended attributes.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

static SAVED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// This download has finished. Nothing happens in a window that isn't private.
pub fn done(file: &Path) {
    if !wl_demo::is_private() || wl_demo::own::broken("address") {
        return;
    }
    SAVED.lock().unwrap().push(file.to_path_buf());
    let file = file.to_path_buf();
    forget_address(&file);
    // (the engine may write it only a moment later)
    std::thread::spawn(move || {
        for wait in [100, 400, 1500, 5000] {
            std::thread::sleep(Duration::from_millis(wait));
            forget_address(&file);
        }
    });
}

/// The window closes, perhaps before all of those moments are over.
pub fn closing() {
    SAVED.lock().unwrap().drain(..).for_each(|f| forget_address(&f));
}

#[cfg(target_os = "linux")]
fn forget_address(file: &Path) {
    use std::os::unix::ffi::OsStrExt;
    extern "C" {
        fn removexattr(path: *const std::ffi::c_char, name: *const std::ffi::c_char) -> std::ffi::c_int;
    }
    let Ok(path) = std::ffi::CString::new(file.as_os_str().as_bytes()) else { return };
    for name in [c"user.xdg.origin.url", c"user.xdg.referrer.url"] {
        unsafe { removexattr(path.as_ptr(), name.as_ptr()) }; // (mostly there is none)
    }
}

#[cfg(windows)]
fn forget_address(file: &Path) {
    let mut zone = file.as_os_str().to_owned();
    zone.push(":Zone.Identifier");
    // (none: then the engine didn't take it for a file from the internet)
    let Ok(now) = std::fs::read(&zone) else { return };
    if let Some(new) = without_address(&String::from_utf8_lossy(&now)) {
        if let Err(e) = std::fs::write(&zone, new) {
            eprintln!("WolfLite: the address a download came from could not be removed: {e}");
        }
    }
}
#[cfg(not(any(windows, target_os = "linux")))]
fn forget_address(_file: &Path) {}

/// Only the zone is left of it. None: there is nothing else in it.
#[cfg_attr(not(windows), allow(dead_code))]
fn without_address(notes: &str) -> Option<String> {
    let zone = notes.lines().find_map(|l| l.trim().strip_prefix("ZoneId=")?.trim().parse::<u8>().ok()).unwrap_or(3);
    let left = format!("[ZoneTransfer]\r\nZoneId={zone}\r\n");
    (notes != left).then_some(left)
}

/// Hears of the downloads of this webview.
#[cfg(windows)]
pub fn install(webview: &wry::WebView) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2_4, COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED};
    use webview2_com::{take_pwstr, DownloadStartingEventHandler, StateChangedEventHandler};
    use windows::core::{Interface, PWSTR};
    use windows::Win32::System::WinRT::EventRegistrationToken;
    use wry::WebViewExtWindows;
    if !wl_demo::is_private() {
        return;
    }
    let started = DownloadStartingEventHandler::create(Box::new(|_, args| {
        let Some(args) = args else { return Ok(()) };
        let changed = StateChangedEventHandler::create(Box::new(|download, _| {
            let Some(download) = download else { return Ok(()) };
            let (mut state, mut path) = (Default::default(), PWSTR::null());
            unsafe {
                download.State(&mut state)?;
                if state == COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED {
                    download.ResultFilePath(&mut path)?;
                    done(Path::new(&take_pwstr(path)));
                }
            }
            Ok(())
        }));
        unsafe { args.DownloadOperation()?.add_StateChanged(&changed, &mut EventRegistrationToken::default()) }
    }));
    let core = unsafe { webview.controller().CoreWebView2() }.and_then(|c| c.cast::<ICoreWebView2_4>());
    if let Err(e) = core.and_then(|c| unsafe { c.add_DownloadStarting(&started, &mut EventRegistrationToken::default()) }) {
        eprintln!("WolfLite: files saved from this tab will keep the address they came from: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mark_of_a_download_stays_and_its_address_goes() {
        let all = "[ZoneTransfer]\r\nZoneId=3\r\nReferrerUrl=https://a.test/secret\r\nHostUrl=https://a.test/secret/file.exe\r\n";
        let left = "[ZoneTransfer]\r\nZoneId=3\r\n";
        assert_eq!(without_address(all).as_deref(), Some(left));
        assert_eq!(without_address(left), None);
        assert_eq!(without_address("[ZoneTransfer]\nZoneId=4\nHostUrl=x").as_deref(), Some("[ZoneTransfer]\r\nZoneId=4\r\n"));
        assert_eq!(without_address("HostUrl=https://a.test/").as_deref(), Some(left), "in doubt it is from the internet");
    }

    #[cfg(windows)]
    #[test]
    fn the_file_itself_is_left_as_it_is() {
        let file = std::env::temp_dir().join(format!("wl-zone-{}.txt", std::process::id()));
        let zone = format!("{}:Zone.Identifier", file.display());
        std::fs::write(&file, "text").unwrap();
        forget_address(&file);
        assert!(std::fs::read(&zone).is_err(), "one without a mark gets none");
        std::fs::write(&zone, "[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://a.test/secret\r\n").unwrap();
        forget_address(&file);
        assert_eq!((std::fs::read_to_string(&file).unwrap(), std::fs::read_to_string(&zone).unwrap()), ("text".into(), "[ZoneTransfer]\r\nZoneId=3\r\n".into()));
        std::fs::remove_file(&file).unwrap();
    }
}
