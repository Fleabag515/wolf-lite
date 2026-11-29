//! Atomic, crash-safe session persistence.

use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::model::{Session, FORMAT_VERSION};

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
        let f = fs::File::create(&tmp)?;
        let mut w = io::BufWriter::new(f);
        serde_json::to_writer(&mut w, &s)?;
        w.flush()?;
        w.get_ref().sync_all()?;
    }
    fs::rename(&tmp, path)
}

/// Load a session, rejecting unknown future formats instead of guessing.
pub fn load(path: &Path) -> io::Result<Session> {
    let f = fs::File::open(path)?;
    let r = io::BufReader::new(f);
    let s: Session = serde_json::from_reader(r)?;
    if s.version > FORMAT_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("session format v{} newer than supported v{}", s.version, FORMAT_VERSION),
        ));
    }
    Ok(s)
}
