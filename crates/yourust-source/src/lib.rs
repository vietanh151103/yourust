//! Music source trait, metadata models, disk cache, rate limiter, and YouTube Music client.

pub mod auth;
pub mod cache;
pub mod http;
pub mod js_solver;
pub mod model;
pub mod rate_limit;
pub mod stream;
pub mod ytm;

pub use auth::AuthCookies;
pub use cache::DiskCache;
#[cfg(not(windows))]
pub use http::UreqTransport;
#[cfg(windows)]
pub use http::WinHttpTransport;
pub use http::{
    DefaultHttpTransport, HttpBytesResponse, HttpFullResponse, HttpResponse, HttpStreamMeta,
    HttpTransport, parse_content_range_total,
};
pub use model::{
    AccountChannel, AccountInfo, AlbumDetail, AlbumId, AlbumRef, AlbumSummary, ArtistDetail,
    ArtistDetailExtras, ArtistId, ArtistRef, ArtistReleaseBrowse, ArtistReleasesPage,
    ArtistSummary, FeedChip, HomeFeed, HomeSection, LikeStatus, MoodGroup, MoodItem, MoodPage,
    PlaylistDetail, PlaylistId, PlaylistPage, PlaylistSummary, SearchPage, SearchResults,
    SearchScope, SearchSuggestionTerm, SearchSuggestions, Thumbnail, TrackCounterpart, TrackCredit,
    TrackDetail, TrackId, TrackRating, TrackSummary, select_thumbnail,
};
pub use rate_limit::RateLimiter;
use std::collections::HashSet;
pub use stream::{
    AudioFmp4Stream, DirectStream, InnerTubeStreamClient, ResolvedVideo, StreamMediaKind,
    VideoFmp4Stream, parse_innertube_player_response, select_hls_media_variant,
};
use thiserror::Error;
pub use ytm::{YtmClient, parse_counterpart_from_next, pick_best_music_video_candidate};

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

    /// Fetches personalized home recommendations filtered by optional mood chip `params`.
    fn get_home_page(&self, params: Option<&str>) -> Result<HomeFeed, SourceError>;

    /// Fetches the next page of home shelves using a continuation token.
    fn get_home_continuation(&self, token: &str) -> Result<HomeFeed, SourceError>;

    /// Fetches browse/explore sections (charts, moods, new releases).
    fn get_explore(&self) -> Result<HomeFeed, SourceError>;

    /// Fetches Moods & Genres category groups from `FEmusic_moods_and_genres`.
    fn get_mood_categories(&self) -> Result<Vec<MoodGroup>, SourceError>;

    /// Fetches playlists and shelves for a selected mood or genre `params`.
    fn get_mood_playlists(&self, params: &str) -> Result<MoodPage, SourceError>;

    /// Searches within the given scope (`Everywhere`, `Library`, or `Uploads`).
    fn search_scoped(&self, query: &str, scope: SearchScope) -> Result<SearchResults, SourceError>;

    /// Fetches the next page of search songs or videos for `query` using `token`.
    fn get_search_continuation(&self, query: &str, token: &str) -> Result<SearchPage, SourceError>;

    /// Fetches live search query suggestions and direct entity matches.
    fn get_search_suggestions(&self, query: &str) -> Result<SearchSuggestions, SourceError>;

    /// Removes a personalized search history entry via its feedback token.
    fn forget_search_suggestion(&self, token: &str) -> Result<(), SourceError>;

    /// Fetches related songs, playlists, and similar artists for `id`.
    fn get_related(&self, id: &TrackId) -> Result<Vec<HomeSection>, SourceError>;

    /// Fetches signed-in account metadata (`Ok(None)` when signed out).
    fn get_account_info(&self) -> Result<Option<AccountInfo>, SourceError>;

    /// Lists YouTube channels and Brand Accounts belonging to the signed-in session.
    fn list_account_channels(&self) -> Result<Vec<AccountChannel>, SourceError>;

    /// Fetches the signed-in user's privately uploaded songs.
    fn get_uploaded_songs(&self) -> Result<Vec<TrackSummary>, SourceError>;

    /// Fetches the signed-in user's library playlists.
    fn get_library_playlists(&self) -> Result<Vec<PlaylistSummary>, SourceError>;

    /// Fetches the signed-in user's saved library albums.
    fn get_library_albums(&self) -> Result<Vec<AlbumSummary>, SourceError>;

    /// Fetches the signed-in user's subscribed/library artists.
    fn get_library_artists(&self) -> Result<Vec<ArtistSummary>, SourceError>;

    /// Fetches a paginated shelf of artist albums or singles.
    fn get_artist_releases(
        &self,
        browse_id: &str,
        params: &str,
        continuation: Option<&str>,
    ) -> Result<ArtistReleasesPage, SourceError>;

    /// Saves or removes a playlist/album audio playlist (`OLAK...` / `PL...`) from the user's library.
    fn save_playlist_to_library(&self, playlist_id: &str, save: bool) -> Result<(), SourceError>;

    /// Subscribes or unsubscribes from an artist/channel by `channel_id`.
    fn set_subscription(&self, channel_id: &str, subscribe: bool) -> Result<(), SourceError>;

    /// Fetches the user's current rating (`Like`, `Dislike`, or `Indifferent`) for a track.
    fn get_track_rating(&self, id: &TrackId) -> Result<Option<TrackRating>, SourceError>;

    /// Sets the user's rating (`Like`, `Dislike`, or `Indifferent`) for a track.
    fn set_track_rating(&self, id: &TrackId, rating: TrackRating) -> Result<(), SourceError>;

    /// Creates a new private playlist with an optional initial list of video IDs.
    fn create_playlist(&self, title: &str, video_ids: &[String])
    -> Result<PlaylistId, SourceError>;

    /// Updates a playlist's title, description, and optional privacy status.
    fn edit_playlist(
        &self,
        id: &PlaylistId,
        title: &str,
        description: &str,
        privacy: Option<&str>,
    ) -> Result<(), SourceError>;

    /// Permanently deletes a user-owned playlist.
    fn delete_playlist(&self, id: &PlaylistId) -> Result<(), SourceError>;

    /// Appends videos to a playlist, optionally rejecting duplicates.
    fn add_playlist_items(
        &self,
        id: &PlaylistId,
        video_ids: &[String],
        check_duplicates: bool,
    ) -> Result<(), SourceError>;

    /// Removes `(video_id, set_video_id)` entries from a playlist.
    fn remove_playlist_items(
        &self,
        id: &PlaylistId,
        items: &[(String, String)],
    ) -> Result<(), SourceError>;

    /// Reorders a playlist item (`set_video_id`) before `successor_set_video_id` (or at the end when `None`).
    fn move_playlist_item(
        &self,
        id: &PlaylistId,
        set_video_id: &str,
        successor_set_video_id: Option<&str>,
    ) -> Result<(), SourceError>;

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

    /// Fetches the initial YouTube comments page JSON for `id` (`{"commentsOff": true}` when disabled).
    fn get_comments(&self, _id: &TrackId) -> Result<serde_json::Value, SourceError> {
        Ok(serde_json::json!({ "commentsOff": true }))
    }

    /// Fetches a continuation or reply page of YouTube comments by token.
    fn get_comments_page(&self, _token: &str) -> Result<serde_json::Value, SourceError> {
        Err(SourceError::Parse("comments page not implemented".into()))
    }

    /// Executes an authenticated YouTube comment mutation (post, reply, or like).
    fn perform_comment_action(
        &self,
        _endpoint: &str,
        _body: &serde_json::Value,
    ) -> Result<serde_json::Value, SourceError> {
        Err(SourceError::AuthRequired)
    }

    /// Fetches structured song credits (`Producer`, `Composer`, `Lyricist`, etc.) for `id`.
    fn get_track_credits(&self, _id: &TrackId) -> Result<Vec<TrackCredit>, SourceError> {
        Ok(Vec::new())
    }

    /// Returns playlist IDs owned by the user that currently contain `id`.
    fn get_playlists_containing_track(
        &self,
        _id: &TrackId,
    ) -> Result<HashSet<String>, SourceError> {
        Ok(HashSet::new())
    }
}
