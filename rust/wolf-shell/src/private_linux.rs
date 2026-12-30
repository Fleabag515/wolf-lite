//! Linux: nothing of a private window may be left when it has ended, however it ended, and it
//! may see nothing that another window has stored.
//!
//! What sites leave (cookies, cache, storage, the list of sites that want encryption, ...) the
//! web engine keeps in memory only: see [`keep_in_memory`]. What WolfLite needs as files, the
//! compiled ad rules and a copy of what Tor knows, is in the window's own folder: see [`folder`].

use std::fs::{DirBuilder, File};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use gtk::glib::{self, gobject_ffi, prelude::*, translate::*};
use webkit2gtk::{WebsiteDataManager, WebsiteDataManagerExt};

const NAME: &str = "wolflite-private-";
/// In the folder, and locked for as long as its window runs.
const LOCK: &str = "in-use";
const SHARED_MEMORY: &str = "/dev/shm";

/// The folder of this window, and what says that it is in use.
static OURS: OnceLock<(PathBuf, Option<File>)> = OnceLock::new();

/// Has the web engine keep everything in memory in this process.
///
/// wry makes the engine's store and only says where a part of it goes; the rest would be in the
/// places that the other windows use. Whether a store is in memory only ("is-ephemeral") can be
/// said only when it is made. So that is made the default here, before wry makes one. (wry's own
/// `with_incognito` gives each tab a store of its own: no two tabs would share a sign-in.)
///
/// To be called before there is any webview, and before there are other threads.
pub fn keep_in_memory() {
    // The graphics driver keeps the shaders of pages on disk, too.
    std::env::set_var("MESA_SHADER_CACHE_DISABLE", "true");
    std::env::set_var("__GL_SHADER_DISK_CACHE", "0");
    let class = glib::Class::<WebsiteDataManager>::from_type(WebsiteDataManager::static_type());
    if let Some(p) = class.as_ref().and_then(|c| c.find_property("is-ephemeral")).filter(|p| p.is::<glib::ParamSpecBoolean>()) {
        let p: *mut gobject_ffi::GParamSpec = p.to_glib_none().0;
        // (GLib reads it when the first store is made, which is below)
        unsafe { (*p.cast::<gobject_ffi::GParamSpecBoolean>()).default_value = glib::ffi::GTRUE };
    }
    std::mem::forget(class); // (what was changed goes with the class)
    if !WebsiteDataManager::builder().build().is_ephemeral() {
        crate::port::cant_start("The web engine would keep files of a private window. Open the page in another window instead.");
    }
}

/// Where the folders of private windows are: in memory if possible. The last one is on a disk.
fn places() -> impl Iterator<Item = PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()).map(PathBuf::from);
    runtime.into_iter().chain([SHARED_MEMORY.into(), wl_demo::data_dir()])
}

/// The folder of this window, for this user only. It is made at the first call.
pub fn folder() -> PathBuf {
    let make = |place: PathBuf| {
        let dir = place.join(format!("{NAME}{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir); // (of one that had the same number)
        DirBuilder::new().mode(0o700).create(&dir).ok()?;
        let lock = File::create(dir.join(LOCK)).ok().filter(|f| f.try_lock().is_ok());
        Some((dir, lock))
    };
    let nowhere = || crate::port::cant_start("There is no folder that WolfLite may use for a private window.");
    OURS.get_or_init(|| places().find_map(make).unwrap_or_else(nowhere)).0.clone()
}

/// The window has closed. This process does it by itself: after an update there may be no
/// program any more that it could start for it.
pub fn forget() {
    let Some((dir, _)) = OURS.get() else { return };
    for _ in 0..40 {
        // (again if the engine or Tor was still writing)
        if std::fs::remove_dir_all(dir).is_ok() || !dir.exists() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// At every start: deletes the folders of private windows that were killed or crashed, also
/// those of older versions, which have the site's cookies and storage in them.
pub fn forget_ended() {
    let user = |p: &Path| std::fs::symlink_metadata(p).ok().filter(|m| m.is_dir()).map(|m| m.uid());
    let me = user(Path::new("/proc/self/"));
    for f in places().filter_map(|p| std::fs::read_dir(p).ok()).flatten().flatten() {
        let name = f.file_name();
        let Some(window) = name.to_str().and_then(|n| n.strip_prefix(NAME)?.parse::<u32>().ok()) else { continue };
        let dir = f.path();
        if window != std::process::id() && me.is_some() && user(&dir) == me && !in_use(&dir, window) {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// Does the window of this folder still run? Its lock says so also where processes can't see
/// each other. An older version has none, and a window that is just starting not yet: then it is
/// the process with this number, if that is a private window. (Numbers are given out again.)
fn in_use(dir: &Path, window: u32) -> bool {
    let locked = File::open(dir.join(LOCK)).is_ok_and(|f| matches!(f.try_lock(), Err(std::fs::TryLockError::WouldBlock)));
    locked || std::fs::read(format!("/proc/{window}/cmdline")).is_ok_and(|c| c.split(|b| *b == 0).any(|a| a.starts_with(b"--private")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_in_use_while_its_window_runs() {
        let dir = std::env::temp_dir().join(format!("wolflite-in-use-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // This process runs, but isn't a private window: it got the number of one that ended.
        let me = std::process::id();
        assert!(!in_use(&dir, me), "no lock");
        let f = File::create(dir.join(LOCK)).unwrap();
        assert!(!in_use(&dir, me), "a lock that nobody holds");
        f.try_lock().unwrap();
        assert!(in_use(&dir, me) && in_use(&dir, u32::MAX), "held");
        drop(f);
        let mut older = std::process::Command::new("sh").args(["-c", "read x", "wolf-shell", "--private", "8090"]).stdin(std::process::Stdio::piped()).spawn().unwrap();
        // (its command line can be read a moment after it was started)
        let seen = (0..100).any(|_| in_use(&dir, older.id()) || { std::thread::sleep(std::time::Duration::from_millis(20)); false });
        assert!(seen, "an older version, which has no lock");
        let _ = older.kill();
        older.wait().unwrap();
        assert!(!in_use(&dir, older.id()), "it has ended");
        let _ = std::fs::remove_dir_all(dir);
    }
}
