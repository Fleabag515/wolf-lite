//! Firefox session file import (`sessionstore.jsonlz4` / `.mozlz4`).
//!
//! Firefox's format: an 8-byte magic `mozLz40\0`, a 4-byte LE decompressed
//! size, then raw LZ4 block data. We decompress and map Firefox's session
//! schema into our model — the baseline for the restore-speed metric.
//!
//! Metric comparison uses the same data through two pipelines:
//! Firefox's (decompress + parse) and the wl-session store.

use crate::model::{Session, Tab, Window};
use serde::Deserialize;
use std::io;

const MOZLZ4_MAGIC: &[u8; 8] = b"mozLz40\0";

/// Decompress a mozlz4 file payload (magic + size + lz4 block).
pub fn decompress(data: &[u8]) -> io::Result<Vec<u8>> {
    if data.len() < 12 || &data[..8] != MOZLZ4_MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "not a mozlz4 file (bad magic)",
        ));
    }
    let size = u32::from_le_bytes([data[8], data[9], data[10], data[11]]) as usize;
    let mut out = vec![0u8; size];
    lz4_flex::block::decompress_into(&data[12..], &mut out)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("lz4: {e}")))?;
    Ok(out)
}

// Firefox sessionstore schema (subset — tolerant to extras).
#[derive(Deserialize)]
struct FxSession {
    #[serde(default)]
    windows: Vec<FxWindow>,
}

#[derive(Deserialize)]
struct FxWindow {
    #[serde(default)]
    tabs: Vec<FxTab>,
}

#[derive(Deserialize)]
struct FxTab {
    #[serde(default)]
    entries: Vec<FxEntry>,
    /// 1-based index of the currently displayed entry.
    #[serde(default)]
    index: usize,
    #[serde(default)]
    pinned: bool,
    /// Hidden tabs are discarded/unloaded in Firefox.
    #[serde(default)]
    hidden: bool,
}

#[derive(Deserialize)]
struct FxEntry {
    #[serde(default)]
    url: String,
    #[serde(default)]
    title: String,
}

/// Parse decompressed sessionstore JSON into our Session model.
///
/// Each tab maps to its *current* entry (Firefox restores lazily; the other
/// entries form the tab's back history — carried forward when our model
/// grows history support).
pub fn parse_sessionstore(json: &str) -> io::Result<Session> {
    let fx: FxSession = serde_json::from_str(json).map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("sessionstore json: {e}"),
        )
    })?;

    let mut windows = Vec::new();
    for w in fx.windows {
        let mut tabs = Vec::new();
        for (i, t) in w.tabs.iter().enumerate() {
            let entry = t
                .entries
                .get(t.index.saturating_sub(1))
                .or_else(|| t.entries.last());
            let Some(entry) = entry else { continue };
            tabs.push(Tab {
                id: i as u64,
                url: entry.url.clone(),
                title: entry.title.clone(),
                pinned: t.pinned,
                discarded: t.hidden,
            });
        }
        let active = w
            .tabs
            .iter()
            .enumerate()
            .find(|(_, t)| !t.hidden)
            .map(|(i, _)| i)
            .unwrap_or(0);
        windows.push(Window { tabs, active });
    }
    Ok(Session::new(windows))
}

/// Full import path: raw `.jsonlz4` bytes → Session.
pub fn import_sessionstore(raw: &[u8]) -> io::Result<Session> {
    let json = decompress(raw)?;
    let json = String::from_utf8(json)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("utf8: {e}")))?;
    parse_sessionstore(&json)
}
