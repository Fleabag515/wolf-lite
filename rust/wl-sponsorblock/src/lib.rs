//! WolfLite SponsorBlock integration.
//!
//! Native crowd-sourced segment skipping (sponsor.ajay.app): a Rust component
//! owns the API client, local cache, offline ingestion, and skip-decision
//! logic; the browser front-end (privileged JS actor observing `<video>`)
//! asks it what to do at playback time.
//!
//! Privacy contract (see docs/research/sponsorblock.md):
//! - k-anonymity hash-prefix queries ONLY (plaintext videoID never leaves)
//! - read-only: no userID, no submissions, no votes, no view telemetry
//! - one query per video, cached by prefix; offline mode via sb-mirror CSVs
//! - opt-in at first run; CC BY-NC-SA 4.0 attribution required in About

pub mod cache;
pub mod client;
pub mod model;
pub mod offline;
pub mod skip;

pub use cache::{now_unix, SegmentCache, DEFAULT_TTL_SECS};
pub use client::{
    hash_prefix, parse_prefix_response, segments_url, SbClient, DEFAULT_PREFIX_CHARS,
};
pub use model::{ActionType, Category, Segment, VideoSegments};
pub use skip::{
    active_mute_segment, active_skip_segment, next_skip_target, next_upcoming_skip_start,
    SkipConfig,
};
