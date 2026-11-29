//! Per-prefix segment cache with TTL, persisted atomically as JSON.
//!
//! Keyed by hash prefix (matching the API's k-anonymity granularity): one
//! prefix may cover several videos; lookups filter by video_id.

use crate::model::VideoSegments;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// Default cache freshness window: 24 h per video.
pub const DEFAULT_TTL_SECS: u64 = 24 * 3600;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedPrefix {
    fetched_at_unix: u64,
    videos: Vec<VideoSegments>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct SegmentCache {
    entries: HashMap<String, CachedPrefix>,
}

impl SegmentCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Store all videos returned for a hash-prefix query.
    pub fn put(&mut self, prefix: &str, videos: Vec<VideoSegments>, now_unix: u64) {
        self.entries.insert(
            prefix.to_string(),
            CachedPrefix {
                fetched_at_unix: now_unix,
                videos,
            },
        );
    }

    /// Fresh segments for `video_id`, or `None` if absent/expired.
    pub fn get_fresh(
        &self,
        video_id: &str,
        now_unix: u64,
        ttl_secs: u64,
    ) -> Option<&VideoSegments> {
        let prefix = crate::client::hash_prefix(video_id, crate::client::DEFAULT_PREFIX_CHARS);
        let entry = self.entries.get(&prefix)?;
        if now_unix.saturating_sub(entry.fetched_at_unix) >= ttl_secs {
            return None;
        }
        entry.videos.iter().find(|v| v.video_id == video_id)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Drop expired entries; returns count removed.
    pub fn prune(&mut self, now_unix: u64, ttl_secs: u64) -> usize {
        let before = self.entries.len();
        self.entries
            .retain(|_, e| now_unix.saturating_sub(e.fetched_at_unix) < ttl_secs);
        before - self.entries.len()
    }

    /// Persist atomically (tmp + fsync + rename) — same pattern as wl-session.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("tmp");
        {
            let f = fs::File::create(&tmp)?;
            let mut w = io::BufWriter::new(f);
            serde_json::to_writer(&mut w, self)?;
            w.flush()?;
            w.get_ref().sync_all()?;
        }
        fs::rename(&tmp, path)
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        let f = fs::File::open(path)?;
        Ok(serde_json::from_reader(io::BufReader::new(f))?)
    }
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
