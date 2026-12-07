//! Music source abstractions for YouRust.
//!
//! Full `MusicSource` trait and YouTube Music client implementation are scheduled for T3.

use serde::{Deserialize, Serialize};

/// Opaque track identifier (for example, a YouTube video ID).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TrackId(pub String);

/// Lightweight metadata summary for a track in lists and search results.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackSummary {
    pub id: TrackId,
    pub title: String,
    pub artists: Vec<String>,
    pub duration_secs: Option<u32>,
}
