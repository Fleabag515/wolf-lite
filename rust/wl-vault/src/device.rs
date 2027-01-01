//! The secret of this computer, where there is no service: a file, which Windows encrypts for
//! this user.

use crate::crypto::Key;
use crate::disk::{now, private, private_folder};
use crate::session::Device;
use crate::types::{DeviceKey, Error};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use zeroize::Zeroizing;

/// Reads it, or makes one.
pub fn of_this_user(folder: &Path) -> Result<Device, Error> {
    private_folder(folder)?;
    let lock = private(&mut OpenOptions::new()).create(true).truncate(false).open(folder.join("lock"))?;
    lock.lock()?;
    let at = folder.join("device");
    let kept = if cfg!(windows) { DeviceKey::Dpapi } else { DeviceKey::File };
    match fs::read(&at) {
        Ok(bytes) => {
            if let Some(secret) = decrypt(&mut Zeroizing::new(bytes)) {
                return Ok(Device { kept, secrets: vec![secret] });
            }
            // Broken, or another Windows account's. The recovery key helps then. It is kept.
            fs::rename(&at, folder.join(format!("device.unreadable-{}", now().as_millis())))?;
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let secret = Key::random()?;
    let new = folder.join("device.new");
    let _ = fs::remove_file(&new);
    let mut file = private(&mut OpenOptions::new()).create_new(true).open(&new)?;
    file.write_all(&encrypt(&secret)?)?;
    file.sync_all()?;
    fs::rename(&new, &at)?;
    Ok(Device { kept, secrets: vec![secret] })
}

#[cfg(not(windows))]
fn encrypt(secret: &Key) -> Result<Zeroizing<Vec<u8>>, Error> {
    Ok(Zeroizing::new(secret.bytes().to_vec()))
}

#[cfg(not(windows))]
fn decrypt(bytes: &mut [u8]) -> Option<Key> {
    Key::take(bytes).ok()
}

#[cfg(windows)]
mod dpapi {
    use super::*;
    use windows::core::w;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::*;
    use zeroize::Zeroize;

    fn blob(bytes: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB { cbData: bytes.len() as u32, pbData: bytes.as_ptr() as *mut u8 }
    }

    /// Copies what Windows gave, wipes it and gives it back.
    unsafe fn taken(out: CRYPT_INTEGER_BLOB) -> Zeroizing<Vec<u8>> {
        let theirs = std::slice::from_raw_parts_mut(out.pbData, out.cbData as usize);
        let ours = Zeroizing::new(theirs.to_vec());
        theirs.zeroize();
        let _ = LocalFree(HLOCAL(out.pbData.cast()));
        ours
    }

    pub fn encrypt(secret: &Key) -> Result<Zeroizing<Vec<u8>>, Error> {
        let mut out = CRYPT_INTEGER_BLOB::default();
        unsafe {
            let name = w!("LiteWolf");
            CryptProtectData(&blob(secret.bytes()), name, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)
                .map_err(|e| Error::Io(e.message()))?;
            Ok(taken(out))
        }
    }

    pub fn decrypt(bytes: &mut [u8]) -> Option<Key> {
        let mut out = CRYPT_INTEGER_BLOB::default();
        unsafe {
            CryptUnprotectData(&blob(bytes), None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).ok()?;
            Key::take(&mut taken(out)).ok()
        }
    }
}
#[cfg(windows)]
use dpapi::{decrypt, encrypt};
