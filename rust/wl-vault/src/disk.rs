//! The folder of one vault: `vault`, `vault.bak` (the one before), `attempts` and `lock`.

use crate::format::{Sealed, LARGEST};
use crate::types::Error;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub struct Folder(PathBuf);

/// As long as it lives, no other process or thread changes the vault.
pub struct Locked(#[allow(dead_code)] File);

pub fn now() -> Duration {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default()
}

/// Opens a file to be written that only its owner can read.
pub fn private(options: &mut OpenOptions) -> &mut OpenOptions {
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(options, 0o600);
    options.write(true)
}

/// Makes a folder that only its owner can open.
pub fn private_folder(at: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(at)?;
    #[cfg(unix)]
    fs::set_permissions(at, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    Ok(())
}

fn read(at: &Path) -> Result<Option<Vec<u8>>, Error> {
    let file = match File::open(at) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let mut bytes = Vec::new();
    file.take(LARGEST as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > LARGEST {
        return Err(Error::Damaged);
    }
    Ok(Some(bytes))
}

impl Folder {
    pub fn new(at: PathBuf) -> Self {
        Self(at)
    }
    fn vault(&self) -> PathBuf {
        self.0.join("vault")
    }
    fn backup(&self) -> PathBuf {
        self.0.join("vault.bak")
    }

    pub fn lock(&self) -> Result<Locked, Error> {
        private_folder(&self.0)?;
        let file = private(&mut OpenOptions::new()).create(true).truncate(false).open(self.0.join("lock"))?;
        file.lock()?;
        Ok(Locked(file))
    }

    /// `None`: there is no vault. One that is gone while its backup is there counts as damaged,
    /// so that no new one is put in its place.
    pub fn read(&self) -> Result<Option<Sealed>, Error> {
        match read(&self.vault())? {
            Some(file) => Sealed::parse(&file).map(Some),
            None if self.backup().exists() => Err(Error::Damaged),
            None => Ok(None),
        }
    }

    /// Puts the new file in the place of the old one, which becomes the backup. Whenever this is
    /// interrupted, one of them is there as a whole. Only for who has read the old one and found
    /// it good.
    pub fn write(&self, _locked: &Locked, file: &[u8]) -> Result<(), Error> {
        let new = self.0.join("vault.new");
        self.put(&new, file)?;
        if self.vault().exists() {
            let old = self.0.join("vault.bak.new");
            let _ = fs::remove_file(&old);
            if fs::hard_link(self.vault(), &old).is_err() {
                self.put(&old, &read(&self.vault())?.ok_or(Error::Damaged)?)?;
            }
            fs::rename(&old, self.backup())?;
        }
        fs::rename(&new, self.vault())?;
        self.sync();
        Ok(())
    }

    /// Like `write`, but the backup gets the new file too: an old one could still be opened with
    /// the master password from before. Both are on the disk before either is put in its place,
    /// so a full disk can't leave a new password or recovery key behind that nobody was told of.
    pub fn write_both(&self, _locked: &Locked, file: &[u8]) -> Result<(), Error> {
        let (new, old) = (self.0.join("vault.new"), self.0.join("vault.bak.new"));
        self.put(&new, file)?;
        self.put(&old, file)?;
        fs::rename(&new, self.vault())?;
        fs::rename(&old, self.backup())?;
        self.sync();
        Ok(())
    }

    /// Puts the damaged vault aside (it is kept) and the backup in its place.
    pub fn use_backup(&self, _locked: &Locked) -> Result<(), Error> {
        let backup = read(&self.backup())?.ok_or(Error::NotFound)?;
        Sealed::parse(&backup)?;
        if self.vault().exists() {
            fs::rename(self.vault(), self.0.join(format!("vault.damaged-{}", now().as_millis())))?;
        }
        let new = self.0.join("vault.new");
        self.put(&new, &backup)?;
        fs::rename(&new, self.vault())?;
        self.sync();
        Ok(())
    }

    /// Puts a restored vault in the place of a damaged one. That and its backup are kept aside.
    pub fn replace(&self, _locked: &Locked, file: &[u8]) -> Result<(), Error> {
        let new = self.0.join("vault.new");
        self.put(&new, file)?;
        let aside = format!("vault.damaged-{}", now().as_millis());
        for (old, name) in [(self.backup(), format!("{aside}.bak")), (self.vault(), aside)] {
            if old.exists() {
                fs::rename(old, self.0.join(name))?;
            }
        }
        fs::rename(&new, self.vault())?;
        self.sync();
        Ok(())
    }

    fn put(&self, at: &Path, bytes: &[u8]) -> Result<(), Error> {
        let _ = fs::remove_file(at); // (left by one that was interrupted)
        let mut file = private(&mut OpenOptions::new()).create_new(true).open(at)?;
        if let Err(e) = file.write_all(bytes).and_then(|()| file.sync_all()) {
            let _ = fs::remove_file(at); // (half of one only takes room on a disk that is full)
            return Err(e.into());
        }
        Ok(())
    }

    /// The renames too are on the disk after this. (Windows has no such thing for a folder.)
    fn sync(&self) {
        #[cfg(unix)]
        if let Ok(folder) = File::open(&self.0) {
            let _ = folder.sync_all();
        }
    }

    // ---- wrong master passwords ----

    /// Counts a try as a wrong one before it is made, so that neither pulling the plug nor
    /// trying many at once helps. Says how long the next one has to wait then.
    pub fn begin_attempt(&self) -> Result<u64, Error> {
        let _locked = self.lock()?;
        let now = now().as_millis() as u64;
        let (wrong, until) = match read(&self.0.join("attempts"))? {
            None => (0, 0),
            Some(b) if b.is_empty() => (0, 0),
            Some(b) if b.len() == 12 => {
                (u32::from_le_bytes(b[..4].try_into().unwrap()), u64::from_le_bytes(b[4..].try_into().unwrap()))
            }
            Some(_) => (10, 0),
        };
        let wait = until.saturating_sub(now).min(delay(wrong) * 1000); // (the clock may have been set back)
        if wait > 0 {
            return Err(Error::Wait { seconds: wait.div_ceil(1000) });
        }
        let wrong = wrong.saturating_add(1);
        self.write_attempts(wrong, now + delay(wrong) * 1000)?;
        Ok(delay(wrong))
    }

    pub fn attempt_was_right(&self) -> Result<(), Error> {
        let _locked = self.lock()?;
        self.write_attempts(0, 0)
    }

    fn write_attempts(&self, wrong: u32, until: u64) -> Result<(), Error> {
        // In place: that works on a full disk too.
        let mut file =
            private(&mut OpenOptions::new()).create(true).truncate(false).open(self.0.join("attempts"))?;
        file.write_all(&[&wrong.to_le_bytes()[..], &until.to_le_bytes()].concat())?;
        file.sync_data()?;
        Ok(())
    }
}

/// Seconds to wait after so many wrong ones in a row.
fn delay(wrong: u32) -> u64 {
    match wrong {
        0 => 0,
        1..=6 => 1 << (wrong - 1),
        _ => 60,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn longer_and_longer() {
        let all: Vec<u64> = (0..10).map(super::delay).collect();
        assert_eq!(all, [0, 1, 2, 4, 8, 16, 32, 60, 60, 60]);
    }
}
