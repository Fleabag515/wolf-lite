//! Where the data folder is, and how the one from before 0.4.4, when LiteWolf was called
//! WolfLite, gets its new name.
//!
//! The folder is renamed as a whole (one step, nothing is copied), and a link stays under the old
//! name. So an old version finds its data as well: one that is still open, or the one that an
//! update which fails puts back. And add-ons on Windows keep their data ([`engine_folder`]). If
//! any of that can't be done, the old folder goes on being used, and the next start tries again.
//! Never are two folders merged, and never is one deleted that has something in it.

use sha2::{Digest, Sha256};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Now, and before 0.4.4.
fn names() -> (PathBuf, PathBuf) {
    let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let parent = if cfg!(windows) {
        env("APPDATA")
    } else if cfg!(target_os = "macos") {
        env("HOME").map(|p| p.join("Library/Application Support"))
    } else {
        env("XDG_DATA_HOME").or_else(|| env("HOME").map(|h| h.join(".local/share")))
    };
    let (new, old) = if cfg!(any(windows, target_os = "macos")) && parent.is_some() { ("LiteWolf", "WolfLite") } else { ("litewolf", "wolflite") };
    let parent = parent.unwrap_or_else(std::env::temp_dir);
    (parent.join(new), parent.join(old))
}

/// Both names the data folder can have if WOLFLITE_DATA_DIR says nothing else.
pub fn usual_data_dirs() -> [PathBuf; 2] {
    let (new, old) = names();
    [new, old]
}

/// The data folder if WOLFLITE_DATA_DIR says nothing else.
pub(crate) fn usual() -> PathBuf {
    let (new, old) = names();
    pick(new, old)
}
/// The old one only where there is no new one.
fn pick(new: PathBuf, old: PathBuf) -> PathBuf {
    if is_there(&old) && !is_taken(&new) { old } else { new }
}
/// (Also if it is a link to a disk that isn't there now: then it isn't to be started without.)
fn is_there(dir: &Path) -> bool {
    std::fs::symlink_metadata(dir).is_ok()
}
/// Is it there, and not just an empty folder?
fn is_taken(dir: &Path) -> bool {
    is_there(dir) && !std::fs::read_dir(dir).is_ok_and(|mut d| d.next().is_none())
}

/// To be called before anything in the data folder is used, and not by a private window, which
/// takes the folder as it is. `patience`: how long to wait for an old version that is about to end.
pub fn carry_over(patience: Duration) {
    if std::env::var_os("WOLFLITE_DATA_DIR").is_some_and(|v| !v.is_empty()) {
        return;
    }
    let (new, old) = names();
    match rename_when_free(&old, &new, patience) {
        Ok(true) => eprintln!("LiteWolf: the data of WolfLite is now in {}", new.display()),
        Ok(false) => {}
        Err(e) => eprintln!("LiteWolf: {} can't be renamed now, and goes on being used: {e}", old.display()),
    }
}

/// True if it was done, false if there is nothing to do.
fn rename_when_free(old: &Path, new: &Path, patience: Duration) -> io::Result<bool> {
    let since = Instant::now();
    loop {
        // (the link there leads to the new one, which is taken then)
        if !is_there(old) || is_taken(new) {
            return Ok(false);
        }
        let done = if in_use(old) { Err(io::Error::new(io::ErrorKind::WouldBlock, "it is open in another version")) } else { rename(old, new) };
        match done {
            Ok(()) => return Ok(true),
            // (somebody else may have done it just now)
            Err(e) if since.elapsed() >= patience => return if is_taken(new) { Ok(false) } else { Err(e) },
            Err(_) => std::thread::sleep(Duration::from_millis(250)),
        }
    }
}

/// Has the one that runs its lock there (see wl-channel)? Those before 0.4.1 have none. On Linux
/// they go on through the link, and on Windows a folder with open files can't be renamed.
fn in_use(dir: &Path) -> bool {
    std::fs::read_dir(dir).into_iter().flatten().flatten().any(|f| {
        let name = f.file_name().to_string_lossy().into_owned();
        // (shared, so that two who look at the same time don't take each other for it)
        name.starts_with("running") && name.ends_with(".lock")
            && std::fs::File::open(f.path()).is_ok_and(|f| matches!(f.try_lock_shared(), Err(std::fs::TryLockError::WouldBlock)))
    })
}

/// Windows: one at a time. It renames what was opened under the old name, also if somebody else
/// has renamed that meanwhile, so that two could take it for their own doing, and one of them
/// would undo it. The file that is locked for this stays, in the folder for temporary files.
#[cfg(windows)]
fn turn(old: &Path) -> io::Result<std::fs::File> {
    let name: String = Sha256::digest(old.to_string_lossy().as_bytes())[..8].iter().map(|b| format!("{b:02x}")).collect();
    let file = std::fs::File::options().create(true).truncate(false).write(true).open(std::env::temp_dir().join(format!("litewolf-{name}.lock")))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => Err(io::Error::new(io::ErrorKind::WouldBlock, "another one is renaming it")),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

fn rename(old: &Path, new: &Path) -> io::Result<()> {
    #[cfg(windows)]
    let _turn = turn(old)?;
    if !is_there(old) || is_taken(new) {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, "another one has just renamed it"));
    }
    let _ = std::fs::remove_dir(new); // (only ever an empty one)
    std::fs::rename(old, new)?;
    if let Err(e) = link(new, old) {
        // Without the link it stays as it was. (If not even that works, the new one is it.)
        return if std::fs::rename(new, old).is_ok() { Err(e) } else { Ok(()) };
    }
    Ok(())
}

#[cfg(unix)]
fn link(to: &Path, at: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(to.file_name().unwrap_or(to.as_os_str()), at)
}
/// A "junction": unlike other links, everybody may make one.
#[cfg(windows)]
fn link(to: &Path, at: &Path) -> io::Result<()> {
    use std::os::windows::process::CommandExt;
    let line = format!("/d /v:off /s /c \"mklink /J \"{}\" \"{}\"\"", at.display(), to.display());
    let done = std::process::Command::new("cmd.exe").raw_arg(line).creation_flags(0x0800_0000).output()?; // CREATE_NO_WINDOW
    if done.status.success() && same(to, at) { Ok(()) } else { Err(io::Error::other("no link could be made")) }
}
fn same(a: &Path, b: &Path) -> bool {
    matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

/// Windows: which folder the engine is to load an add-on from that it knows by `id`. An add-on
/// without a key of its own has an id that is made from its folder's name, and what it keeps
/// goes by that id. One from before the data folder was renamed therefore goes on being loaded
/// by way of the link.
pub(crate) fn engine_folder(dir: PathBuf, id: &str) -> PathBuf {
    let (new, old) = names();
    by_way_of(dir, id, &new, &old)
}
fn by_way_of(dir: PathBuf, id: &str, new: &Path, old: &Path) -> PathBuf {
    let Ok(rest) = dir.strip_prefix(new) else { return dir };
    let before = old.join(rest);
    if id == id_of_folder(&before) && same(&before, &dir) { before } else { dir }
}
/// As Chromium makes it: the checksum of the path, in UTF-16, with a capital drive letter.
fn id_of_folder(dir: &Path) -> String {
    let mut name = dir.to_string_lossy().into_owned();
    if name.as_bytes().get(1) == Some(&b':') {
        name[..1].make_ascii_uppercase();
    }
    let bytes: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
    Sha256::digest(bytes)[..16].iter().flat_map(|b| [b >> 4, b & 15]).map(|n| (b'a' + n) as char).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Dir {
            let d = std::env::temp_dir().join(format!("litewolf-place-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&d);
            fs::create_dir_all(&d).unwrap();
            Dir(d)
        }
        fn both(&self) -> (PathBuf, PathBuf) {
            (self.0.join("wolflite"), self.0.join("litewolf"))
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const FILES: [&str; 11] = [
        "settings.json", "bookmarks.json", "tabs.json", "history.json", "imported-history.json", "addons.json", "addons/ff-1/manifest.json",
        "webview/cookies", "webview/localstorage/https_a.test_0.localstorage", "vault/vault", "running.lock",
    ];
    /// As 0.4.3 leaves it.
    fn fill(old: &Path) {
        for f in FILES {
            fs::create_dir_all(old.join(f).parent().unwrap()).unwrap();
            fs::write(old.join(f), format!("what is in {f}")).unwrap();
        }
    }
    fn is_whole(dir: &Path) -> bool {
        FILES.iter().all(|f| fs::read_to_string(dir.join(f)).is_ok_and(|t| t == format!("what is in {f}")))
    }

    #[test]
    fn the_data_of_0_4_3_arrives_whole_and_an_old_version_finds_it_too() {
        let d = Dir::new("whole");
        let (old, new) = d.both();
        assert_eq!(pick(new.clone(), old.clone()), new, "nothing there yet");
        assert!(!rename_when_free(&old, &new, Duration::ZERO).unwrap() && !is_there(&new));
        fill(&old);
        assert_eq!(pick(new.clone(), old.clone()), old, "until it is renamed");
        fs::create_dir(&new).unwrap(); // an empty folder is in nobody's way
        assert!(rename_when_free(&old, &new, Duration::ZERO).unwrap());
        assert!(is_whole(&new) && is_whole(&old) && same(&old, &new));
        assert_eq!(pick(new.clone(), old.clone()), new);
        assert!(!rename_when_free(&old, &new, Duration::ZERO).unwrap(), "only once");
        // What a version that is still open writes arrives as well.
        fs::write(old.join("bookmarks.json"), "one more").unwrap();
        assert_eq!(fs::read_to_string(new.join("bookmarks.json")).unwrap(), "one more");
    }

    #[test]
    fn a_new_folder_that_is_there_is_left_alone() {
        let d = Dir::new("both");
        let (old, new) = d.both();
        fill(&old);
        fs::create_dir(&new).unwrap();
        fs::write(new.join("bookmarks.json"), "newer").unwrap();
        assert!(!rename_when_free(&old, &new, Duration::ZERO).unwrap());
        assert_eq!(pick(new.clone(), old.clone()), new);
        assert!(is_whole(&old) && !same(&old, &new));
        assert_eq!((fs::read_dir(&new).unwrap().count(), fs::read_to_string(new.join("bookmarks.json")).unwrap()), (1, "newer".into()));
    }

    #[test]
    fn what_cannot_be_renamed_goes_on_being_used() {
        let d = Dir::new("stuck");
        let (old, new) = d.both();
        fill(&old);
        // There is no such place, so it can't be moved there.
        let nowhere = d.0.join("missing").join("litewolf");
        assert!(rename_when_free(&old, &nowhere, Duration::ZERO).is_err());
        assert_eq!(pick(nowhere, old.clone()), old);
        assert!(is_whole(&old));
        // A version that runs has it. Once that has ended, it can be.
        let runs = fs::File::open(old.join("running.lock")).unwrap();
        runs.lock().unwrap();
        assert!(rename_when_free(&old, &new, Duration::ZERO).is_err());
        assert_eq!(pick(new.clone(), old.clone()), old);
        assert!(!is_there(&new));
        std::thread::scope(|s| {
            s.spawn(move || {
                std::thread::sleep(Duration::from_millis(400));
                drop(runs);
            });
            assert!(rename_when_free(&old, &new, Duration::from_secs(20)).unwrap());
        });
        assert!(is_whole(&new));
    }

    #[test]
    fn several_that_start_at_once_do_it_once() {
        let d = Dir::new("race");
        let (old, new) = d.both();
        fill(&old);
        let done: usize = std::thread::scope(|s| {
            let all: Vec<_> = (0..8).map(|_| s.spawn(|| rename_when_free(&old, &new, Duration::from_secs(5)).unwrap() as usize)).collect();
            all.into_iter().map(|t| t.join().unwrap()).sum()
        });
        assert_eq!(done, 1);
        assert!(is_whole(&new) && same(&old, &new) && fs::read_dir(&d.0).unwrap().count() == 2);
    }

    #[test]
    fn an_add_on_from_before_keeps_the_id_it_has_from_its_folder() {
        let d = Dir::new("addon");
        let (old, new) = d.both();
        fill(&old);
        let (before, now) = (old.join("addons").join("ff-1"), new.join("addons").join("ff-1"));
        rename_when_free(&old, &new, Duration::ZERO).unwrap();
        let from = |id: &str| by_way_of(now.clone(), id, &new, &old);
        assert_eq!(from(&id_of_folder(&before)), before);
        assert_eq!(from(&id_of_folder(&now)), now, "added since");
        assert_eq!(from("cjpalhdlnbpafiamejdnhcphjbkeiagm"), now, "it has a key, so the folder doesn't matter");
        assert_eq!(from(""), now);
        let _ = fs::remove_file(&old).or_else(|_| fs::remove_dir(&old));
        assert_eq!(from(&id_of_folder(&before)), now, "without the link");
        assert_eq!(id_of_folder(Path::new("c:\\a")), id_of_folder(Path::new("C:\\a")));
    }
}
