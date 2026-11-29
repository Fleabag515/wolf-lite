//! SponsorBlock data model.
//!
//! Wire names mirror the current SponsorBlock API (verified 2026-11-29:
//! wiki.sponsor.ajay.app/w/Types). Unknown categories/actions parse into
//! `Other` so a server-side taxonomy addition never breaks the client.

use serde::{Deserialize, Serialize};

/// Segment categories (subset with meanings per SponsorBlock wiki).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Category {
    #[serde(rename = "sponsor")]
    Sponsor,
    #[serde(rename = "selfpromo")]
    SelfPromo,
    #[serde(rename = "interaction")]
    Interaction,
    #[serde(rename = "intro")]
    Intro,
    #[serde(rename = "outro")]
    Outro,
    #[serde(rename = "preview")]
    Preview,
    #[serde(rename = "hook")]
    Hook,
    #[serde(rename = "music_offtopic")]
    MusicOfftopic,
    #[serde(rename = "filler")]
    Filler,
    #[serde(rename = "poi_highlight")]
    PoiHighlight,
    #[serde(rename = "exclusive_access")]
    ExclusiveAccess,
    #[serde(rename = "chapter")]
    Chapter,
    /// Server added a category we don't know yet.
    #[serde(untagged)]
    Other(String),
}

impl Category {
    /// Wire name used by the SponsorBlock API.
    pub fn as_str(&self) -> &str {
        match self {
            Category::Sponsor => "sponsor",
            Category::SelfPromo => "selfpromo",
            Category::Interaction => "interaction",
            Category::Intro => "intro",
            Category::Outro => "outro",
            Category::Preview => "preview",
            Category::Hook => "hook",
            Category::MusicOfftopic => "music_offtopic",
            Category::Filler => "filler",
            Category::PoiHighlight => "poi_highlight",
            Category::ExclusiveAccess => "exclusive_access",
            Category::Chapter => "chapter",
            Category::Other(s) => s,
        }
    }

    pub fn parse(s: &str) -> Category {
        serde_json::from_value(serde_json::Value::String(s.into()))
            .unwrap_or_else(|_| Category::Other(s.into()))
    }
}

/// What a segment does when active.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ActionType {
    #[serde(rename = "skip")]
    Skip,
    #[serde(rename = "mute")]
    Mute,
    #[serde(rename = "full")]
    Full,
    #[serde(rename = "poi")]
    Poi,
    #[serde(rename = "chapter")]
    Chapter,
    /// Server added an action we don't know yet.
    #[serde(untagged)]
    Other(String),
}

impl ActionType {
    pub fn as_str(&self) -> &str {
        match self {
            ActionType::Skip => "skip",
            ActionType::Mute => "mute",
            ActionType::Full => "full",
            ActionType::Poi => "poi",
            ActionType::Chapter => "chapter",
            ActionType::Other(s) => s,
        }
    }

    pub fn parse(s: &str) -> ActionType {
        serde_json::from_value(serde_json::Value::String(s.into()))
            .unwrap_or_else(|_| ActionType::Other(s.into()))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    /// SponsorBlock segment UUID (stable identifier for voting/skip-report).
    #[serde(default)]
    pub uuid: String,
    pub category: Category,
    pub action: ActionType,
    /// Start time in seconds.
    pub start: f64,
    /// End time in seconds (exclusive). `full` segments report [0, 0].
    pub end: f64,
}

impl Segment {
    pub fn new(
        uuid: impl Into<String>,
        category: Category,
        action: ActionType,
        start: f64,
        end: f64,
    ) -> Self {
        Segment {
            uuid: uuid.into(),
            category,
            action,
            start,
            end,
        }
    }

    /// True for `full` video actions ([0, 0] on the wire).
    pub fn is_full_video(&self) -> bool {
        self.action == ActionType::Full && self.start == 0.0 && self.end == 0.0
    }

    pub fn contains(&self, t: f64) -> bool {
        t >= self.start && t < self.end
    }
}

impl PartialOrd for Segment {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        self.start.partial_cmp(&other.start)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VideoSegments {
    /// Platform video identifier (e.g. YouTube video ID).
    pub video_id: String,
    pub segments: Vec<Segment>,
}

impl VideoSegments {
    /// Segments matching a given action.
    pub fn with_action(&self, action: &ActionType) -> Vec<&Segment> {
        self.segments
            .iter()
            .filter(|s| &s.action == action)
            .collect()
    }
}
