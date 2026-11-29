//! Atomic, crash-safe session persistence.
//!
//! File format v2: `WLSE0001` magic + LE uncompressed size + LZ4 block of the
//! versioned JSON envelope. Compressed because session files ship per save —
//! Firefox's own sessionstore is LZ4; ours matches that without giving up
//! the versioned envelope. v1 plain-JSON files are still readable (migration).

use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::model::{Session, FORMAT_VERSION};

/// File-level magic + format tag for the compressed container.
pub const FILE_MAGIC: &[u8; 8] = b"WLSE0001";

/// Save `session` atomically: write to `path.tmp`, fsync, then rename over
/// `path`. A crash mid-write leaves the previous session intact.
pub fn save(session: &Session, path: &Path) -> io::Result<()> {
    let mut s = session.clone();
    s.version = FORMAT_VERSION;
    s.saved_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    let tmp = path.with_extension("tmp");
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    {
        let json = serde_json::to_vec(&s)?;
        let mut f = fs::File::create(&tmp)?;
        f.write_all(FILE_MAGIC)?;
        f.write_all(&(json.len() as u32).to_le_bytes())?;
        f.write_all(&lz4_flex::block::compress(&json))?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)
}

/// Load a session from the compressed container (or legacy plain JSON),
/// rejecting unknown future formats instead of guessing.
pub fn load(path: &Path) -> io::Result<Session> {
    let bytes = fs::read(path)?;
    let json: Vec<u8> = if bytes.len() >= 12 && &bytes[..8] == FILE_MAGIC {
        let size = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
        let mut out = vec![0u8; size];
        lz4_flex::block::decompress_into(&bytes[12..], &mut out)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("lz4: {e}")))?;
        out
    } else {
        bytes // legacy v1 plain-JSON file
    };

    let s: Session = serde_json::from_slice(&json)?;
    if s.version > FORMAT_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "session format v{} newer than supported v{}",
                s.version, FORMAT_VERSION
            ),
        ));
    }
    Ok(s)
}
