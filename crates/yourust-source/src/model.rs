//! Domain data models for YouRust music sources.

use serde::{Deserialize, Serialize};

/// Opaque track identifier (e.g. a YouTube video ID).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TrackId(pub String);

/// Opaque album browse identifier.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AlbumId(pub String);

/// Opaque artist channel/browse identifier.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ArtistId(pub String);

/// Opaque playlist identifier (with or without `VL` prefix).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PlaylistId(pub String);

/// Artwork thumbnail URL with optional pixel dimensions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Thumbnail {
    pub url: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// Selects the thumbnail closest to `target_width` (preferring >= `target_width` when available).
pub fn select_thumbnail(thumbs: &[Thumbnail], target_width: u32) -> Option<&Thumbnail> {
    if thumbs.is_empty() {
        return None;
    }
    let best_ge = thumbs
        .iter()
        .filter(|t| t.width.is_some_and(|w| w >= target_width))
        .min_by_key(|t| t.width.unwrap_or(u32::MAX) - target_width);
    if best_ge.is_some() {
        return best_ge;
    }
    thumbs
        .iter()
        .max_by_key(|t| t.width.unwrap_or(0))
        .or_else(|| thumbs.last())
}

/// Reference to an artist displayed alongside a track or album.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtistRef {
    pub id: Option<ArtistId>,
    pub name: String,
}

/// Reference to an album displayed alongside a track.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlbumRef {
    pub id: Option<AlbumId>,
    pub title: String,
}

/// Lightweight metadata summary for a track in lists and search results.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackSummary {
    pub id: TrackId,
    pub title: String,
    pub artists: Vec<String>,
    pub artist_refs: Vec<ArtistRef>,
    pub album: Option<AlbumRef>,
    pub duration_secs: Option<u32>,
    pub thumbnails: Vec<Thumbnail>,
}

/// Detailed track metadata returned by `get_track`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackDetail {
    pub id: TrackId,
    pub title: String,
    pub artists: Vec<String>,
    pub channel_id: Option<ArtistId>,
    pub duration_secs: Option<u32>,
    pub thumbnails: Vec<Thumbnail>,
    pub is_playable: bool,
}

/// Compact album entry returned in search results and artist discography.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlbumSummary {
    pub id: AlbumId,
    pub title: String,
    pub artists: Vec<String>,
    pub year: Option<String>,
    pub thumbnails: Vec<Thumbnail>,
}

/// Full album details including tracklist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlbumDetail {
    pub id: AlbumId,
    pub title: String,
    pub artists: Vec<String>,
    pub year: Option<String>,
    pub thumbnails: Vec<Thumbnail>,
    pub tracks: Vec<TrackSummary>,
}

/// Compact artist entry returned in search results.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtistSummary {
    pub id: ArtistId,
    pub name: String,
    pub subscribers: Option<String>,
    pub thumbnails: Vec<Thumbnail>,
}

/// Artist profile with top tracks and albums.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtistDetail {
    pub id: ArtistId,
    pub name: String,
    pub description: Option<String>,
    pub subscribers: Option<String>,
    pub thumbnails: Vec<Thumbnail>,
    pub top_tracks: Vec<TrackSummary>,
    pub albums: Vec<AlbumSummary>,
}

/// Combined search output across tracks, albums, and artists.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SearchResults {
    pub tracks: Vec<TrackSummary>,
    pub albums: Vec<AlbumSummary>,
    pub artists: Vec<ArtistSummary>,
    pub from_cache: bool,
}

/// Compact playlist entry shown in Library / Playlists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistSummary {
    pub id: PlaylistId,
    pub title: String,
    pub subtitle: Option<String>,
    pub thumbnails: Vec<Thumbnail>,
}

/// Detailed playlist view with tracklist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistDetail {
    pub id: PlaylistId,
    pub title: String,
    pub subtitle: Option<String>,
    pub thumbnails: Vec<Thumbnail>,
    pub tracks: Vec<TrackSummary>,
}

/// Single shelf/carousel section on Home or Explore pages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HomeSection {
    pub title: String,
    pub tracks: Vec<TrackSummary>,
    pub albums: Vec<AlbumSummary>,
    pub playlists: Vec<PlaylistSummary>,
}

/// Feed returned by `get_home` and `get_explore`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct HomeFeed {
    pub sections: Vec<HomeSection>,
    pub from_cache: bool,
}

/// Like state for a YouTube Music track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LikeStatus {
    Liked,
    Indifferent,
}

/// Paired Audio Track (`ATV`) and Official Music Video (`OMV`) identifiers for a song.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackCounterpart {
    pub source_id: String,
    pub video_id: Option<String>,
    pub audio_id: Option<String>,
    pub via: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_closest_thumbnail_to_target_width() {
        let thumbs = vec![
            Thumbnail {
                url: "https://example.com/60.jpg".to_string(),
                width: Some(60),
                height: Some(60),
            },
            Thumbnail {
                url: "https://example.com/120.jpg".to_string(),
                width: Some(120),
                height: Some(120),
            },
            Thumbnail {
                url: "https://example.com/544.jpg".to_string(),
                width: Some(544),
                height: Some(544),
            },
        ];
        assert_eq!(
            select_thumbnail(&thumbs, 120).map(|t| t.url.as_str()),
            Some("https://example.com/120.jpg")
        );
        assert_eq!(
            select_thumbnail(&thumbs, 100).map(|t| t.url.as_str()),
            Some("https://example.com/120.jpg")
        );
        assert_eq!(
            select_thumbnail(&thumbs, 800).map(|t| t.url.as_str()),
            Some("https://example.com/544.jpg")
        );
    }
}
