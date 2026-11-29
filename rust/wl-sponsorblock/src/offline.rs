//! Offline mode: ingest SponsorBlock database CSVs (sb-mirror increments).
//!
//! Tolerant parsing: indexes columns by header name, skips malformed rows —
//! dump schemas evolve; we only need videoID/startTime/endTime/category/
//! actionType (+ optional UUID).

use crate::model::{ActionType, Category, Segment, VideoSegments};
use std::collections::HashMap;
use std::io::Read;

/// Expected column names in `sponsorTimes.csv` / clean variants.
const COL_VIDEO: &str = "videoID";
const COL_START: &str = "startTime";
const COL_END: &str = "endTime";
const COL_CATEGORY: &str = "category";
const COL_ACTION: &str = "actionType";
const COL_UUID: &str = "UUID";

/// Parse CSV text into per-video segment lists. Rows missing required
/// columns or with non-numeric times are skipped (counted in the result).
pub fn parse_csv(text: &str) -> (Vec<VideoSegments>, usize) {
    let mut reader = csv::ReaderBuilder::new()
        .flexible(true)
        .has_headers(true)
        .from_reader(text.as_bytes());

    let headers = match reader.headers() {
        Ok(h) => h.clone(),
        Err(_) => return (Vec::new(), 0),
    };
    let idx = |name: &str| headers.iter().position(|h| h.eq_ignore_ascii_case(name));

    let (i_video, i_start, i_end, i_cat, i_action, i_uuid) = match (
        idx(COL_VIDEO),
        idx(COL_START),
        idx(COL_END),
        idx(COL_CATEGORY),
        idx(COL_ACTION),
        idx(COL_UUID),
    ) {
        (Some(a), Some(b), Some(c), Some(d), Some(e), f) => (a, b, c, d, e, f),
        _ => return (Vec::new(), 0), // not a SponsorBlock-shaped dump
    };

    let mut groups: HashMap<String, Vec<Segment>> = HashMap::new();
    let mut skipped = 0usize;

    for row in reader.records() {
        let row = match row {
            Ok(r) => r,
            Err(_) => {
                skipped += 1;
                continue;
            }
        };
        let (video, cat, act) = (
            row.get(i_video).unwrap_or(""),
            row.get(i_cat).unwrap_or(""),
            row.get(i_action).unwrap_or(""),
        );
        let (start, end) = match (
            row.get(i_start).and_then(|v| v.trim().parse::<f64>().ok()),
            row.get(i_end).and_then(|v| v.trim().parse::<f64>().ok()),
        ) {
            (Some(s), Some(e)) if e > s => (s, e),
            _ => {
                skipped += 1;
                continue;
            }
        };
        let uuid = i_uuid.and_then(|i| row.get(i)).unwrap_or("").to_string();
        groups
            .entry(video.to_string())
            .or_default()
            .push(Segment::new(
                uuid,
                Category::parse(cat),
                ActionType::parse(act),
                start,
                end,
            ));
    }

    let videos: Vec<VideoSegments> = groups
        .into_iter()
        .map(|(video_id, segments)| VideoSegments { video_id, segments })
        .collect();
    (videos, skipped)
}

/// Convenience: read a CSV file from disk and parse it.
pub fn parse_csv_file(path: &std::path::Path) -> std::io::Result<(Vec<VideoSegments>, usize)> {
    let mut text = String::new();
    std::fs::File::open(path)?.read_to_string(&mut text)?;
    Ok(parse_csv(&text))
}
