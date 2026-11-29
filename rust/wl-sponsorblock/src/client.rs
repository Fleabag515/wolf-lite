//! SponsorBlock API client — read-only, k-anonymity only.
//!
//! Privacy contract (checked at review; see docs/research/sponsorblock.md):
//! - queries use the SHA-256 hash-prefix endpoint; the plaintext videoID is
//!   NEVER transmitted
//! - no userID, no submissions, no votes, no view telemetry
//! - one query per video; results cached by prefix

use crate::model::{ActionType, Category, Segment, VideoSegments};
use serde::Deserialize;
use sha2::{Digest, Sha256};

pub const DEFAULT_ENDPOINT: &str = "https://sponsor.ajay.app";
/// k-anonymity prefix length recommended by the API docs (4 hex chars).
pub const DEFAULT_PREFIX_CHARS: usize = 4;
/// Polite identification; the API asks clients to set a meaningful UA.
pub const CLIENT_UA: &str = concat!("WolfLite/", env!("CARGO_PKG_VERSION"));

/// SHA-256 of `video_id`, hex-encoded, truncated to `chars` chars.
pub fn hash_prefix(video_id: &str, chars: usize) -> String {
    let digest = Sha256::digest(video_id.as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    hex.chars().take(chars).collect()
}

/// Hash-prefix segments endpoint for a given prefix.
pub fn segments_url(endpoint: &str, prefix: &str) -> String {
    format!(
        "{}/api/skipSegments/{}",
        endpoint.trim_end_matches('/'),
        prefix
    )
}

/// One raw segment inside a video record. Tolerant: unknown
/// categories/actions become `Other`, missing optional fields default.
#[derive(Debug, Clone, Deserialize)]
pub struct RawSegment {
    /// [start, end] in seconds.
    pub segment: (f64, f64),
    #[serde(default)]
    pub category: String,
    #[serde(rename = "actionType", default)]
    pub action_type: String,
    #[serde(rename = "UUID", default)]
    pub uuid: String,
    #[serde(rename = "videoDuration", default)]
    pub video_duration: f64,
    #[serde(default)]
    pub locked: i64,
    #[serde(default)]
    pub votes: i64,
    #[serde(default)]
    pub description: String,
}

/// The hash-prefix endpoint returns video-grouped records:
/// `[{ "videoID": ..., "segments": [ ... ] }]` (verified live 2026-11-29).
#[derive(Debug, Clone, Deserialize)]
pub struct RawVideo {
    #[serde(rename = "videoID", default)]
    pub video_id: String,
    #[serde(default)]
    pub segments: Vec<RawSegment>,
}

impl RawVideo {
    pub fn into_video_segments(self) -> VideoSegments {
        VideoSegments {
            video_id: self.video_id,
            segments: self
                .segments
                .into_iter()
                .map(|s| {
                    Segment::new(
                        s.uuid,
                        Category::parse(&s.category),
                        ActionType::parse(&s.action_type),
                        s.segment.0,
                        s.segment.1,
                    )
                })
                .collect(),
        }
    }
}

/// Parse a hash-prefix response into per-video segment lists.
pub fn parse_prefix_response(body: &str) -> Result<Vec<VideoSegments>, serde_json::Error> {
    let raws: Vec<RawVideo> = serde_json::from_str(body)?;
    Ok(raws
        .into_iter()
        .filter(|v| !v.video_id.is_empty())
        .map(RawVideo::into_video_segments)
        .collect())
}

/// Opaque client error — the browser layer decides retry/ UX policy.
#[derive(Debug)]
pub enum SbError {
    /// Boxed: `ureq::Error` is large and the cold path.
    Http(Box<ureq::Error>),
    Read(std::io::Error),
    Parse(serde_json::Error),
}

impl From<ureq::Error> for SbError {
    fn from(e: ureq::Error) -> Self {
        SbError::Http(Box::new(e))
    }
}

impl From<std::io::Error> for SbError {
    fn from(e: std::io::Error) -> Self {
        SbError::Read(e)
    }
}

impl From<serde_json::Error> for SbError {
    fn from(e: serde_json::Error) -> Self {
        SbError::Parse(e)
    }
}

/// Blocking HTTP fetch for a video's segments via hash prefix.
pub struct SbClient {
    endpoint: String,
    agent: ureq::Agent,
}

impl SbClient {
    pub fn new() -> Self {
        SbClient::with_endpoint(DEFAULT_ENDPOINT)
    }

    pub fn with_endpoint(endpoint: impl Into<String>) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout(std::time::Duration::from_secs(10))
            .user_agent(CLIENT_UA)
            .build();
        SbClient {
            endpoint: endpoint.into(),
            agent,
        }
    }

    /// Fetch segments for `video_id` using the k-anonymity hash-prefix path.
    /// Returns (prefix used, videos matching the prefix — filter by ID).
    pub fn fetch_segments(&self, video_id: &str) -> Result<(String, Vec<VideoSegments>), SbError> {
        let prefix = hash_prefix(video_id, DEFAULT_PREFIX_CHARS);
        let url = segments_url(&self.endpoint, &prefix);
        let body = self.agent.get(&url).call()?.into_string()?;
        let videos = parse_prefix_response(&body)?;
        Ok((prefix, videos))
    }
}

impl Default for SbClient {
    fn default() -> Self {
        Self::new()
    }
}
