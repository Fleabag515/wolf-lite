//! Unpacks an add-on package into a folder. Firefox's .xpi files, and Chrome's .crx files
//! after their header, are .zip files.
//!
//! The package comes from the internet, so nothing in it is taken on trust: names that
//! would land outside the folder or mean something special to Windows refuse the whole
//! package, sizes are limited while unpacking (not just as promised), and every file has
//! to match its checksum.

use std::io::Read;
use std::path::{Component, Path, PathBuf};

const MAX_FILES: usize = 20_000;
const MAX_TOTAL: u64 = 400 * 1024 * 1024;

fn u16_at(b: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?) as usize)
}
fn u32_at(b: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize)
}

/// Where a file named `name` goes below the folder, or None if it must not be written.
pub fn safe_path(name: &str) -> Option<PathBuf> {
    let path = Path::new(name);
    let fine = |part: &str| {
        let stem = part.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
        let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit());
        !device && !part.ends_with(['.', ' ']) && !part.chars().any(|c| c.is_control() || "\\:*?\"<>|".contains(c))
    };
    let ok = !name.is_empty()
        && name.len() < 400
        && !name.starts_with('/')
        && name.trim_end_matches('/').split('/').all(|p| !p.is_empty() && fine(p))
        && path.components().all(|c| matches!(c, Component::Normal(_)));
    ok.then(|| path.to_path_buf())
}

struct Entry<'a> {
    name: String,
    deflated: bool,
    crc: u32,
    size: u64,
    data: &'a [u8],
}

fn entries(zip: &[u8]) -> Option<Result<Vec<Entry<'_>>, String>> {
    // The directory's position is in the last record, which a comment may follow.
    let from = zip.len().saturating_sub(65_557);
    let end = from + zip[from..].windows(4).rposition(|w| w == b"PK\x05\x06")?;
    zip.get(end..end + 22)?;
    let (count, mut at) = (u16_at(zip, end + 10)?, u32_at(zip, end + 16)?);
    if count > MAX_FILES {
        return Some(Err("too many files in it".into()));
    }
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        if zip.get(at..at + 4)? != b"PK\x01\x02" {
            return None;
        }
        let (flags, method) = (u16_at(zip, at + 8)?, u16_at(zip, at + 10)?);
        let (crc, packed, size) = (u32_at(zip, at + 16)?, u32_at(zip, at + 20)?, u32_at(zip, at + 24)?);
        let (name_len, extra, comment) = (u16_at(zip, at + 28)?, u16_at(zip, at + 30)?, u16_at(zip, at + 32)?);
        let local = u32_at(zip, at + 42)?;
        let name = String::from_utf8(zip.get(at + 46..at + 46 + name_len)?.to_vec()).ok()?;
        at += 46 + name_len + extra + comment;
        if flags & 1 != 0 || !matches!(method, 0 | 8) {
            return Some(Err(format!("{name} is packed in a way that isn't supported")));
        }
        if zip.get(local..local + 4)? != b"PK\x03\x04" {
            return None;
        }
        let data = local + 30 + u16_at(zip, local + 26)? + u16_at(zip, local + 28)?;
        out.push(Entry { name, deflated: method == 8, crc: crc as u32, size: size as u64, data: zip.get(data..data + packed)? });
    }
    Some(Ok(out))
}

/// Unpacks `zip` into `dir`, which must not hold anything yet.
pub fn unpack(zip: &[u8], dir: &Path) -> Result<(), String> {
    let entries = entries(zip).unwrap_or_else(|| Err("the file is damaged".into()))?;
    let mut left = MAX_TOTAL;
    for e in entries {
        let Some(rel) = safe_path(&e.name) else { return Err(format!("it has a file with a name that isn't allowed ({})", e.name.escape_debug())) };
        let to = dir.join(rel);
        if e.name.ends_with('/') {
            std::fs::create_dir_all(&to).map_err(|x| x.to_string())?;
            continue;
        }
        if e.size > left {
            return Err("it is too big".into());
        }
        let mut bytes = Vec::with_capacity(e.size as usize);
        // One byte more than promised, so a file that unpacks to more is noticed.
        let read = if e.deflated {
            flate2::read::DeflateDecoder::new(e.data).take(e.size + 1).read_to_end(&mut bytes)
        } else {
            e.data.take(e.size + 1).read_to_end(&mut bytes)
        };
        let mut crc = flate2::Crc::new();
        crc.update(&bytes);
        if read.is_err() || bytes.len() as u64 != e.size || crc.sum() != e.crc {
            return Err(format!("{} in it is damaged", e.name));
        }
        left -= e.size;
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|x| x.to_string())?;
        }
        std::fs::write(&to, bytes).map_err(|x| format!("could not write {}: {x}", to.display()))?;
    }
    Ok(())
}

/// Makes a .zip of `files` for the tests.
#[cfg(test)]
pub fn pack(files: &[(&str, &[u8])]) -> Vec<u8> {
    use std::io::Write;
    let (mut out, mut dir) = (Vec::new(), Vec::new());
    for (name, data) in files {
        let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(data).unwrap();
        let packed = z.finish().unwrap();
        let mut crc = flate2::Crc::new();
        crc.update(data);
        let mut common = Vec::new();
        common.extend(20u16.to_le_bytes());
        common.extend(0u16.to_le_bytes());
        common.extend(8u16.to_le_bytes());
        common.extend(0u32.to_le_bytes());
        common.extend(crc.sum().to_le_bytes());
        common.extend((packed.len() as u32).to_le_bytes());
        common.extend((data.len() as u32).to_le_bytes());
        common.extend((name.len() as u16).to_le_bytes());
        common.extend(0u16.to_le_bytes());
        let at = out.len() as u32;
        out.extend(b"PK\x03\x04");
        out.extend(&common);
        out.extend(name.as_bytes());
        out.extend(&packed);
        dir.extend(b"PK\x01\x02\x14\x00");
        dir.extend(&common);
        dir.extend([0u8; 10]);
        dir.extend(at.to_le_bytes());
        dir.extend(name.as_bytes());
    }
    let (n, at, len) = (files.len() as u16, out.len() as u32, dir.len() as u32);
    out.extend(dir);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend(n.to_le_bytes());
    out.extend(n.to_le_bytes());
    out.extend(len.to_le_bytes());
    out.extend(at.to_le_bytes());
    out.extend([0u8; 2]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("wl-zip-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn unpacks_files_and_folders() {
        let d = dir("ok");
        let big = vec![7u8; 300_000];
        unpack(&pack(&[("manifest.json", b"{}"), ("a/b/c.js", b"1"), ("big.bin", &big), ("empty.txt", b"")]), &d).unwrap();
        assert_eq!(std::fs::read(d.join("a/b/c.js")).unwrap(), b"1");
        assert_eq!(std::fs::read(d.join("big.bin")).unwrap(), big);
        assert!(d.join("empty.txt").is_file());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_package_that_tries_to_write_elsewhere_is_refused() {
        for bad in ["../evil.exe", "a/../../evil", "/etc/x", "C:/x", "C:x", "a\\..\\x", "a//b", "NUL", "aux.js", "x/com1.txt", "end.", "tab\t", "", "a/./b"] {
            assert_eq!(safe_path(bad), None, "{bad:?}");
            if !bad.is_empty() {
                let d = dir("bad");
                assert!(unpack(&pack(&[("ok.txt", b"1"), (bad, b"2")]), &d).unwrap_err().contains("isn't allowed"), "{bad:?}");
                assert!(!d.parent().unwrap().join("evil.exe").exists());
                let _ = std::fs::remove_dir_all(d);
            }
        }
        for good in ["manifest.json", "_locales/en/messages.json", "img/icon 1.png", "com10.js", "console.js", "a.b/c.d", "folder/"] {
            assert!(safe_path(good).is_some(), "{good:?}");
        }
    }

    #[test]
    fn damaged_or_dishonest_files_are_refused() {
        let d = dir("damaged");
        let good = pack(&[("a.txt", b"hello hello hello")]);
        for cut in [0, 1, 10, good.len() / 2, good.len() - 1] {
            assert!(unpack(&good[..cut], &d).is_err(), "cut at {cut}");
        }
        let directory = good.windows(4).rposition(|w| w == b"PK\x01\x02").unwrap();
        let mut lies = good.clone();
        lies[directory + 24] = 5; // says it is 5 bytes long
        assert!(unpack(&lies, &d).unwrap_err().contains("damaged"));
        let mut flipped = good.clone();
        flipped[directory + 16] ^= 1; // a wrong checksum
        assert!(unpack(&flipped, &d).unwrap_err().contains("damaged"));
        let mut huge = good;
        huge[directory + 24..directory + 28].copy_from_slice(&0xF000_0000u32.to_le_bytes());
        assert!(unpack(&huge, &d).unwrap_err().contains("too big"));
        let _ = std::fs::remove_dir_all(d);
    }
}
