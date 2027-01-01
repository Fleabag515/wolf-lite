//! Keys: how they are made, kept in memory and wrapped.

use crate::types::{Error, Secret};
use argon2::{Algorithm, Argon2, Block, Params, Version};
use chacha20poly1305::aead::{AeadInPlace, KeyInit};
use chacha20poly1305::{Tag, XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::ptr::NonNull;
use std::sync::Mutex;
use zeroize::{Zeroize, Zeroizing};

pub const NONCE: usize = 24;
pub const TAG: usize = 16;

pub fn random<const N: usize>() -> Result<[u8; N], Error> {
    let mut bytes = [0; N];
    getrandom::getrandom(&mut bytes).map_err(|_| Error::Io("the system gives no random numbers".into()))?;
    Ok(bytes)
}

/// 32 bytes in a memory page of their own, which isn't swapped to the disk or put in a crash
/// dump where the system allows that, and is wiped when dropped.
pub struct Key(NonNull<[u8; 32]>);

// Nothing but this has the address, and it is written only before it is shared.
unsafe impl Send for Key {}
unsafe impl Sync for Key {}

const PAGE: usize = 4096;

impl Key {
    pub fn zero() -> Result<Self, Error> {
        let none = || Error::Io("out of memory".into());
        // (a whole page, zeroed, from the system)
        #[cfg(unix)]
        let at = unsafe {
            let at = libc::mmap(
                std::ptr::null_mut(),
                PAGE,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANON,
                -1,
                0,
            );
            if at == libc::MAP_FAILED {
                return Err(none());
            }
            libc::mlock(at, PAGE);
            #[cfg(target_os = "linux")]
            libc::madvise(at, PAGE, libc::MADV_DONTDUMP);
            at
        };
        #[cfg(windows)]
        let at = unsafe {
            use windows::Win32::System::Memory::*;
            let at = VirtualAlloc(None, PAGE, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
            if !at.is_null() {
                let _ = VirtualLock(at, PAGE);
            }
            at
        };
        NonNull::new(at.cast()).map(Self).ok_or_else(none)
    }

    pub fn random() -> Result<Self, Error> {
        let mut key = Self::zero()?;
        getrandom::getrandom(key.as_mut()).map_err(|_| Error::Io("the system gives no random numbers".into()))?;
        Ok(key)
    }

    /// Takes the bytes over and wipes where they were.
    pub fn take(from: &mut [u8]) -> Result<Self, Error> {
        let mut key = Self::zero()?;
        if from.len() != 32 {
            return Err(Error::Damaged);
        }
        key.as_mut().copy_from_slice(from);
        from.zeroize();
        Ok(key)
    }

    pub fn bytes(&self) -> &[u8; 32] {
        unsafe { self.0.as_ref() }
    }
    fn as_mut(&mut self) -> &mut [u8; 32] {
        unsafe { self.0.as_mut() }
    }
    /// Without the time giving away where they differ.
    pub fn same(&self, other: &Key) -> bool {
        self.bytes().iter().zip(other.bytes()).fold(0, |d, (a, b)| d | (a ^ b)) == 0
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        self.as_mut().zeroize();
        #[cfg(unix)]
        unsafe {
            libc::munmap(self.0.as_ptr().cast(), PAGE);
        }
        #[cfg(windows)]
        unsafe {
            use windows::Win32::System::Memory::*;
            let _ = VirtualFree(self.0.as_ptr().cast(), 0, MEM_RELEASE);
        }
    }
}

/// How much work it is to try one master password.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Kdf {
    pub m_kib: u32,
    pub t: u32,
    pub p: u32,
}

impl Kdf {
    pub const STANDARD: Kdf = Kdf { m_kib: 256 * 1024, t: 3, p: 1 };
    /// A file that asks for less was tampered with.
    pub const LEAST: Kdf = Kdf { m_kib: 64 * 1024, t: 2, p: 1 };
    /// One that asks for more is there to use up the memory.
    pub const MOST: Kdf = Kdf { m_kib: 1024 * 1024, t: 16, p: 8 };

    pub fn fits(&self, least: &Kdf) -> bool {
        (least.m_kib..=Self::MOST.m_kib).contains(&self.m_kib)
            && (least.t..=Self::MOST.t).contains(&self.t)
            && (least.p..=Self::MOST.p).contains(&self.p)
    }

    /// The key that a master password and the secret of this computer make together.
    pub fn key(&self, master: &Secret, salt: &[u8; 16], device: &Key) -> Result<Key, Error> {
        static ONE_AT_A_TIME: Mutex<()> = Mutex::new(()); // it takes a lot of memory
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let odd = |_| Error::Damaged;
        let params = Params::new(self.m_kib, self.t, self.p, Some(32)).map_err(odd)?;
        let mut blocks: Vec<Block> = Vec::new();
        blocks
            .try_reserve_exact(params.block_count())
            .map_err(|_| Error::Io("not enough memory to unlock".into()))?;
        blocks.resize(params.block_count(), Block::new());
        let mut stretched = Zeroizing::new([0u8; 32]);
        let made = Argon2::new(Algorithm::Argon2id, Version::V0x13, params).hash_password_into_with_memory(
            master.expose().as_bytes(),
            salt,
            &mut *stretched,
            &mut blocks[..],
        );
        for block in &mut blocks {
            block.zeroize();
        }
        made.map_err(odd)?;
        derive(device.bytes(), &*stretched, b"wolflite-vault master key")
    }
}

/// HKDF-SHA256.
pub fn derive(salt: &[u8], from: &[u8], what_for: &[u8]) -> Result<Key, Error> {
    let mut key = Key::zero()?;
    Hkdf::<Sha256>::new(Some(salt), from).expand(what_for, key.as_mut()).expect("32 bytes are not too many");
    Ok(key)
}

/// Encrypts in place. The result is longer by [`TAG`].
pub fn seal(key: &Key, nonce: &[u8; NONCE], with: &[u8], data: &mut Vec<u8>) -> Result<(), Error> {
    let tag = XChaCha20Poly1305::new(key.bytes().into())
        .encrypt_in_place_detached(XNonce::from_slice(nonce), with, data)
        .map_err(|_| Error::TooLarge)?;
    data.extend_from_slice(&tag);
    Ok(())
}

/// The other way round. `None`: the key is wrong, or the data or `with` was changed.
pub fn open(key: &Key, nonce: &[u8; NONCE], with: &[u8], mut data: Vec<u8>) -> Option<Zeroizing<Vec<u8>>> {
    let text = data.len().checked_sub(TAG)?;
    let tag = *Tag::from_slice(&data[text..]);
    data.truncate(text);
    let mut data = Zeroizing::new(data);
    XChaCha20Poly1305::new(key.bytes().into())
        .decrypt_in_place_detached(XNonce::from_slice(nonce), with, &mut data, &tag)
        .ok()?;
    Some(data)
}

/// The recovery key as text: 256 bits and 24 to find typing mistakes, in base 32 without the
/// letters that look like others (Crockford's), in groups of four.
pub fn recovery_to_text(key: &Key) -> Secret {
    let mut bytes = Zeroizing::new([0u8; 35]);
    bytes[..32].copy_from_slice(key.bytes());
    bytes[32..].copy_from_slice(&recovery_check(key));
    let mut text = Zeroizing::new(String::with_capacity(70));
    for five in bytes.chunks(5) {
        let n = five.iter().fold(0u64, |n, b| n << 8 | *b as u64);
        for group in [20, 0] {
            if !text.is_empty() {
                text.push('-');
            }
            for at in (0..4).rev() {
                text.push(DIGITS[(n >> (group + at * 5) & 31) as usize] as char);
            }
        }
    }
    Secret::new(text.as_str())
}

const DIGITS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

fn recovery_check(key: &Key) -> [u8; 3] {
    let sum = Sha256::new().chain_update(b"wolflite-vault recovery check").chain_update(key.bytes()).finalize();
    [sum[0], sum[1], sum[2]]
}

pub fn recovery_from_text(text: &Secret) -> Result<Key, Error> {
    let mut bytes = Zeroizing::new([0u8; 35]);
    let mut count = 0;
    for c in text.expose().chars().filter(|c| !c.is_whitespace() && *c != '-') {
        let c = match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        };
        let digit = DIGITS.iter().position(|d| *d as char == c).ok_or(Error::RecoveryKeyTypo)?;
        if count == 56 {
            return Err(Error::RecoveryKeyTypo);
        }
        for bit in 0..5 {
            let at = count * 5 + bit;
            bytes[at / 8] |= ((digit >> (4 - bit) & 1) as u8) << (7 - at % 8);
        }
        count += 1;
    }
    if count != 56 {
        return Err(Error::RecoveryKeyTypo);
    }
    let check = [bytes[32], bytes[33], bytes[34]];
    let key = Key::take(&mut bytes[..32])?;
    if recovery_check(&key) != check {
        return Err(Error::RecoveryKeyTypo);
    }
    Ok(key)
}
