//! Skip-decision logic — pure functions, no I/O, heavily tested.
//!
//! The browser front-end polls playback time and asks these functions what
//! to do; they never touch the network.

use crate::model::Segment;

/// The segment active at playback time `t`, if any.
///
/// If several segments overlap (shouldn't happen in SponsorBlock data, but
/// don't assume), the earliest-starting one wins for deterministic behavior.
pub fn active_segment<'a>(segments: &'a [Segment], t: f64) -> Option<&'a Segment> {
    segments
        .iter()
        .filter(|s| s.contains(t))
        .min_by(|a, b| a.start.partial_cmp(&b.start).unwrap())
}

/// Where to resume after skipping the segment at `t` — i.e. the segment's
/// end. Returns `None` when nothing should be skipped at `t`.
pub fn next_segment_start(segments: &[Segment], t: f64) -> Option<f64> {
    active_segment(segments, t).map(|s| s.end)
}
