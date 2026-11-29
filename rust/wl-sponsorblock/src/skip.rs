//! Skip-decision logic — pure functions, no I/O, heavily tested.
//!
//! The browser front-end (privileged JS actor) observes playback time and
//! asks these functions what to do; they never touch the network.

use crate::model::{ActionType, Category, Segment};
use std::collections::HashSet;

/// User configuration: which categories auto-skip.
///
/// Defaults follow the SponsorBlock wiki recommendation: skip the classic
/// set, keep `filler` off ("strongly recommended to not use this in a client
/// by default"), `poi_highlight`/`chapter` are navigation aids, not skips.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkipConfig {
    pub enabled: HashSet<Category>,
}

impl Default for SkipConfig {
    fn default() -> Self {
        SkipConfig {
            enabled: [
                Category::Sponsor,
                Category::SelfPromo,
                Category::Interaction,
                Category::Intro,
                Category::Outro,
                Category::Preview,
                Category::MusicOfftopic,
            ]
            .into_iter()
            .collect(),
        }
    }
}

fn candidates<'a>(segments: &'a [Segment], config: &SkipConfig, action: &ActionType) -> Vec<&'a Segment> {
    segments
        .iter()
        .filter(|s| {
            &s.action == action
                && config.enabled.contains(&s.category)
                && s.end > s.start
        })
        .collect()
}

fn active_from<'a>(pool: &[&'a Segment], t: f64) -> Option<&'a Segment> {
    pool.iter()
        .filter(|s| s.contains(t))
        .min_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
        .copied()
}

/// The segment to skip at playback time `t`, if any.
pub fn active_skip_segment<'a>(
    segments: &'a [Segment],
    t: f64,
    config: &SkipConfig,
) -> Option<&'a Segment> {
    active_from(&candidates(segments, config, &ActionType::Skip), t)
}

/// Where to seek after skipping at `t` — the segment's end.
pub fn next_skip_target<'a>(segments: &'a [Segment], t: f64, config: &SkipConfig) -> Option<f64> {
    active_skip_segment(segments, t, config).map(|s| s.end)
}

/// The segment to mute at playback time `t`, if any (mute actions overlap
/// only the noisy part; restore audio when it ends).
pub fn active_mute_segment<'a>(
    segments: &'a [Segment],
    t: f64,
    config: &SkipConfig,
) -> Option<&'a Segment> {
    active_from(&candidates(segments, config, &ActionType::Mute), t)
}

/// Playback position of the earliest future skip start at or after `t` —
/// lets the UI warn ("sponsor in 3…2…") or fast-seek intelligently.
pub fn next_upcoming_skip_start<'a>(
    segments: &'a [Segment],
    t: f64,
    config: &SkipConfig,
) -> Option<f64> {
    candidates(segments, config, &ActionType::Skip)
        .iter()
        .filter(|s| s.start >= t)
        .map(|s| s.start)
        .min_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
}
