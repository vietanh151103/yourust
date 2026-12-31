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
    #[serde(default)]
    pub audio_playlist_id: Option<String>,
}

/// Compact artist entry returned in search results.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtistSummary {
    pub id: ArtistId,
    pub name: String,
    pub subscribers: Option<String>,
    pub thumbnails: Vec<Thumbnail>,
}

/// Source descriptor for loading paginated artist albums/singles shelves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtistReleaseBrowse {
    pub browse_id: String,
    pub params: String,
    pub single: bool,
}

/// Paginated page of artist albums or singles.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ArtistReleasesPage {
    pub albums: Vec<AlbumSummary>,
    pub continuation: Option<String>,
}

/// Extended artist shelves & subscription metadata (boxed to keep `ArtistDetail` compact).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ArtistDetailExtras {
    pub subscribed: bool,
    pub channel_id: Option<String>,
    pub monthly_audience: Option<String>,
    pub mix: Option<String>,
    pub top_playlist: Option<String>,
    pub singles: Vec<AlbumSummary>,
    pub videos: Vec<TrackSummary>,
    pub library: Vec<TrackSummary>,
    pub library_list: Option<String>,
    pub similar_artists: Vec<ArtistSummary>,
    pub playlists: Vec<PlaylistSummary>,
    pub albums_browse: Option<ArtistReleaseBrowse>,
    pub singles_browse: Option<ArtistReleaseBrowse>,
}

/// Artist profile with top tracks, albums, singles, playlists, and similar artists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtistDetail {
    pub id: ArtistId,
    pub name: String,
    pub description: Option<String>,
    pub subscribers: Option<String>,
    pub thumbnails: Vec<Thumbnail>,
    pub top_tracks: Vec<TrackSummary>,
    pub albums: Vec<AlbumSummary>,
    #[serde(default)]
    pub extras: Box<ArtistDetailExtras>,
}

/// Combined search output across tracks, albums, and artists.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SearchResults {
    pub tracks: Vec<TrackSummary>,
    #[serde(default)]
    pub videos: Vec<TrackSummary>,
    pub albums: Vec<AlbumSummary>,
    pub artists: Vec<ArtistSummary>,
    #[serde(default)]
    pub playlists: Vec<PlaylistSummary>,
    #[serde(default)]
    pub tracks_continuation: Option<String>,
    #[serde(default)]
    pub videos_continuation: Option<String>,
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
    #[serde(default)]
    pub set_video_ids: Vec<Option<String>>,
    #[serde(default)]
    pub owned: bool,
    #[serde(default)]
    pub continuation: Option<String>,
}

/// Single continuation page of tracks for a playlist or Liked Songs.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PlaylistPage {
    pub tracks: Vec<TrackSummary>,
    #[serde(default)]
    pub set_video_ids: Vec<Option<String>>,
    #[serde(default)]
    pub continuation: Option<String>,
}

/// Filter chip shown at the top of the Home feed (`FEmusic_home`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedChip {
    pub title: String,
    pub params: Option<String>,
    pub selected: bool,
}

/// Single shelf/carousel section on Home, Explore, Mood, or Related pages.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct HomeSection {
    pub title: String,
    pub tracks: Vec<TrackSummary>,
    pub albums: Vec<AlbumSummary>,
    pub playlists: Vec<PlaylistSummary>,
    #[serde(default)]
    pub artists: Vec<ArtistSummary>,
    #[serde(default)]
    pub strapline: Option<String>,
    #[serde(default)]
    pub strap_thumb: Option<String>,
}

/// Feed returned by `get_home`, `get_home_page`, `get_home_continuation`, and `get_explore`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct HomeFeed {
    #[serde(default)]
    pub chips: Vec<FeedChip>,
    pub sections: Vec<HomeSection>,
    #[serde(default)]
    pub continuation: Option<String>,
    pub from_cache: bool,
}

/// Mood or genre button returned by `FEmusic_moods_and_genres`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoodItem {
    pub title: String,
    pub params: String,
    pub color: u32,
}

/// Group of mood/genre categories (e.g., Moods & moments, Genres).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoodGroup {
    pub title: String,
    pub moods: Vec<MoodItem>,
}

/// Page of playlists/shelves for a selected mood or genre.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MoodPage {
    pub params: String,
    pub title: String,
    pub sections: Vec<HomeSection>,
}

/// Scope filter for search queries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum SearchScope {
    #[default]
    Everywhere,
    Library,
    Uploads,
}

/// Single paginated slice of search tracks/videos from `get_search_continuation`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SearchPage {
    pub tracks: Vec<TrackSummary>,
    pub continuation: Option<String>,
}

/// Autocomplete query suggestion (optionally carrying a feedback token to forget from history).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchSuggestionTerm {
    pub text: String,
    pub forget_token: Option<String>,
}

/// Combined autocomplete text suggestions and direct entity hits.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SearchSuggestions {
    pub terms: Vec<SearchSuggestionTerm>,
    pub tracks: Vec<TrackSummary>,
    pub albums: Vec<AlbumSummary>,
    pub artists: Vec<ArtistSummary>,
    pub playlists: Vec<PlaylistSummary>,
}

/// Signed-in YouTube Music account profile metadata from `account_menu`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AccountInfo {
    pub name: Option<String>,
    pub handle: Option<String>,
    pub photo_url: Option<String>,
}

/// A YouTube channel / Brand Account returned by `account/accounts_list`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AccountChannel {
    pub name: String,
    pub handle: Option<String>,
    pub has_channel: bool,
    pub page_id: Option<String>,
    pub is_selected: bool,
}

/// Full rating state for a YouTube Music track (`Like`, `Dislike`, `Indifferent`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrackRating {
    Like,
    Dislike,
    Indifferent,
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

/// Structured song credit entry (e.g. Producer, Composer, Lyricist) for a track.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackCredit {
    pub role: String,
    pub names: Vec<String>,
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
