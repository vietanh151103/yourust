//! Music source trait, metadata models, disk cache, rate limiter, and YouTube Music client.

pub mod auth;
pub mod cache;
pub mod http;
pub mod model;
pub mod rate_limit;
pub mod stream;
pub mod ytm;

pub use auth::AuthCookies;
pub use cache::DiskCache;
#[cfg(windows)]
pub use http::WinHttpTransport;
pub use http::{HttpBytesResponse, HttpResponse, HttpTransport};
pub use model::{
    select_thumbnail, AlbumDetail, AlbumId, AlbumRef, AlbumSummary, ArtistDetail, ArtistId,
    ArtistRef, ArtistSummary, HomeFeed, HomeSection, LikeStatus, PlaylistDetail, PlaylistId,
    PlaylistSummary, SearchResults, Thumbnail, TrackCounterpart, TrackDetail, TrackId,
    TrackSummary,
};
pub use rate_limit::RateLimiter;
pub use stream::{
    parse_innertube_player_response, select_hls_media_variant, DirectStream, InnerTubeStreamClient,
    StreamMediaKind,
};
use thiserror::Error;
pub use ytm::{parse_counterpart_from_next, pick_best_music_video_candidate, YtmClient};

/// Errors raised by a [`MusicSource`] implementation.
#[derive(Debug, Error)]
pub enum SourceError {
    #[error("invalid source input: {0}")]
    InvalidInput(String),
    #[error("sign-in required for this operation")]
    AuthRequired,
    #[error("HTTP request error: {0}")]
    Http(String),
    #[error("JSON parse/serialize error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("disk cache I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("metadata parse error: {0}")]
    Parse(String),
    #[error("rate limited by remote service (HTTP 429)")]
    RateLimited,
    #[error("remote service returned verification/block challenge: {0}")]
    BlockedByChallenge(String),
}

/// Abstract music catalog provider so YouTube-specific API details stay isolated.
pub trait MusicSource: Send + Sync {
    /// Searches for tracks, albums, and artists matching `query`.
    fn search(&self, query: &str) -> Result<SearchResults, SourceError>;

    /// Fetches personalized home recommendations (or public feed when signed out).
    fn get_home(&self) -> Result<HomeFeed, SourceError>;

    /// Fetches browse/explore sections (charts, moods, new releases).
    fn get_explore(&self) -> Result<HomeFeed, SourceError>;

    /// Fetches the signed-in user's library playlists.
    fn get_library_playlists(&self) -> Result<Vec<PlaylistSummary>, SourceError>;

    /// Fetches the signed-in user's Liked Songs playlist.
    fn get_liked_songs(&self) -> Result<PlaylistDetail, SourceError>;

    /// Fetches the signed-in user's playback history.
    fn get_history(&self) -> Result<Vec<TrackSummary>, SourceError>;

    /// Fetches detailed metadata for a single track.
    fn get_track(&self, id: &TrackId) -> Result<TrackDetail, SourceError>;

    /// Fetches album metadata and tracklist.
    fn get_album(&self, id: &AlbumId) -> Result<AlbumDetail, SourceError>;

    /// Fetches artist profile, top tracks, and albums.
    fn get_artist(&self, id: &ArtistId) -> Result<ArtistDetail, SourceError>;

    /// Fetches playlist metadata and tracklist.
    fn get_playlist(&self, id: &PlaylistId) -> Result<PlaylistDetail, SourceError>;

    /// Fetches radio / up-next recommendations seeded by `seed_track`.
    fn get_radio_queue(&self, seed_track: &TrackId) -> Result<Vec<TrackSummary>, SourceError>;

    /// Updates the like status (`Liked` or `Indifferent`) for a track.
    fn set_like_status(&self, id: &TrackId, status: LikeStatus) -> Result<(), SourceError>;

    /// Downloads (or loads from disk cache) cover artwork bytes for `url`.
    fn fetch_cover_art(&self, url: &str) -> Result<Vec<u8>, SourceError>;

    /// Fetches untimed plain lyrics from YouTube Music's track sheet, if available.
    fn get_track_lyrics(&self, id: &TrackId) -> Result<Option<String>, SourceError>;

    /// Resolves the paired Official Music Video (`OMV`) / Audio Track (`ATV`) counterpart for a track.
    fn resolve_counterpart(
        &self,
        id: &TrackId,
        title: Option<&str>,
        artist: Option<&str>,
        duration_secs: Option<u32>,
    ) -> Result<Option<TrackCounterpart>, SourceError>;
}
