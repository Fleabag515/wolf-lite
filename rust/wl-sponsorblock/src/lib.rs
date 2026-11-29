//! WolfLite SponsorBlock integration.
//!
//! Native crowd-sourced segment skipping (sponsor.ajay.app): a Rust component
//! owns the API client, local cache, and skip-decision logic; the browser
//! front-end asks it "what's at time T" rather than talking to the network.
//!
//! Privacy rules (checked at review time):
//! - only query for recognized video URLs on supported sites
//! - cache aggressively; support offline operation from DB dumps
//! - no user identifier on read-only queries (pending API research)
//!
//! See docs/research/sponsorblock.md once finalized.

pub mod model;
pub mod skip;

pub use model::{Category, Segment, VideoSegments};
pub use skip::{active_segment, next_segment_start};
