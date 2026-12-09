//! Unofficial YouTube Music InnerTube (`WEB_REMIX`) client implementing [`MusicSource`].

use crate::auth::AuthCookies;
use crate::cache::DiskCache;
use crate::http::HttpTransport;
use crate::model::{
    AlbumDetail, AlbumId, AlbumRef, AlbumSummary, ArtistDetail, ArtistId, ArtistRef, ArtistSummary,
    HomeFeed, HomeSection, LikeStatus, PlaylistDetail, PlaylistId, PlaylistSummary, SearchResults,
    Thumbnail, TrackCounterpart, TrackDetail, TrackId, TrackSummary,
};
use crate::rate_limit::RateLimiter;
use crate::{MusicSource, SourceError};
use log::{debug, warn};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::RwLock;
use std::time::Duration;

const SEARCH_URL: &str = "https://music.youtube.com/youtubei/v1/search?prettyPrint=false";
const PLAYER_URL: &str = "https://music.youtube.com/youtubei/v1/player?prettyPrint=false";
const BROWSE_URL: &str = "https://music.youtube.com/youtubei/v1/browse?prettyPrint=false";
const NEXT_URL: &str = "https://music.youtube.com/youtubei/v1/next?prettyPrint=false";
const LIKE_URL: &str = "https://music.youtube.com/youtubei/v1/like/like?prettyPrint=false";
const REMOVELIKE_URL: &str =
    "https://music.youtube.com/youtubei/v1/like/removelike?prettyPrint=false";

const ORIGIN: &str = "https://music.youtube.com";
const CLIENT_NAME: &str = "WEB_REMIX";
const CLIENT_VERSION: &str = "1.20261201.01.00";
const DEFAULT_MIN_INTERVAL: Duration = Duration::from_millis(1000);

const SEARCH_CACHE_TTL: Duration = Duration::from_secs(15 * 60);
const HOME_CACHE_TTL: Duration = Duration::from_secs(10 * 60);
const EXPLORE_CACHE_TTL: Duration = Duration::from_secs(15 * 60);
const LIBRARY_CACHE_TTL: Duration = Duration::from_secs(5 * 60);
const HISTORY_CACHE_TTL: Duration = Duration::from_secs(3 * 60);
const METADATA_CACHE_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const RADIO_CACHE_TTL: Duration = Duration::from_secs(10 * 60);
const COVER_CACHE_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const COUNTERPART_CACHE_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const VIDEO_SEARCH_PARAMS: &str = "EgWKAQIQAWoKEAkQChAFEAMQBA==";
const SONGS_SEARCH_PARAMS: &str = "EgWKAQIIAWoKEAkQChAFEAMQBA==";

/// YouTube Music client backed by a pluggable [`HttpTransport`], disk cache, and rate limiter.
pub struct YtmClient<T: HttpTransport> {
    transport: T,
    cache: DiskCache,
    limiter: RateLimiter,
    cover_limiter: RateLimiter,
    search_enrich_limiter: RateLimiter,
    auth: RwLock<Option<AuthCookies>>,
}

#[cfg(windows)]
impl YtmClient<crate::http::WinHttpTransport> {
    /// Creates a production client using Windows WinHTTP, a disk cache, and a 1 req/sec limiter.
    pub fn new(cache_dir: impl Into<PathBuf>) -> Self {
        Self::with_transport(
            crate::http::WinHttpTransport::new(),
            cache_dir,
            DEFAULT_MIN_INTERVAL,
        )
    }
}

impl<T: HttpTransport> YtmClient<T> {
    /// Creates a client with a custom transport and rate-limit interval (useful for tests).
    pub fn with_transport(
        transport: T,
        cache_dir: impl Into<PathBuf>,
        min_interval: Duration,
    ) -> Self {
        Self {
            transport,
            cache: DiskCache::new(cache_dir),
            limiter: RateLimiter::new(min_interval),
            cover_limiter: RateLimiter::new(min_interval.min(Duration::from_millis(40))),
            search_enrich_limiter: RateLimiter::new(min_interval.min(Duration::from_millis(350))),
            auth: RwLock::new(None),
        }
    }

    /// Updates or clears the authenticated session cookies used on InnerTube requests.
    pub fn set_auth_cookies(&self, auth: Option<AuthCookies>) {
        let mut guard = match self.auth.write() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        *guard = auth;
    }

    /// Returns true if authenticated cookies are currently configured.
    pub fn is_authenticated(&self) -> bool {
        let guard = match self.auth.read() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.is_some()
    }

    /// Returns the total number of actual network requests sent so far (cache hits excluded).
    pub fn network_requests(&self) -> u64 {
        self.limiter.request_count() + self.search_enrich_limiter.request_count()
    }

    fn auth_snapshot(&self) -> Option<AuthCookies> {
        let guard = match self.auth.read() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.clone()
    }

    fn auth_scope(&self) -> &'static str {
        if self.is_authenticated() {
            "auth"
        } else {
            "anon"
        }
    }

    fn require_auth(&self) -> Result<(), SourceError> {
        if self.is_authenticated() {
            Ok(())
        } else {
            Err(SourceError::AuthRequired)
        }
    }

    fn innertube_context() -> Value {
        json!({
            "client": {
                "clientName": CLIENT_NAME,
                "clientVersion": CLIENT_VERSION,
                "hl": "en",
                "gl": "US"
            }
        })
    }

    fn post_innertube(&self, url: &str, payload: &Value) -> Result<Value, SourceError> {
        self.post_innertube_with_limiter(url, payload, &self.limiter)
    }

    fn post_innertube_with_limiter(
        &self,
        url: &str,
        payload: &Value,
        limiter: &RateLimiter,
    ) -> Result<Value, SourceError> {
        limiter.acquire();

        let mut header_owned: Vec<(&str, String)> = vec![
            ("Origin", ORIGIN.to_string()),
            ("Referer", format!("{ORIGIN}/")),
            ("X-Origin", ORIGIN.to_string()),
            ("X-YouTube-Client-Name", "67".to_string()),
            ("X-YouTube-Client-Version", CLIENT_VERSION.to_string()),
        ];

        if let Some(auth) = self.auth_snapshot() {
            header_owned.push(("Cookie", auth.cookie_header().to_string()));
            header_owned.push(("X-Goog-AuthUser", "0".to_string()));
            if let Some(sapi_hdr) = auth.current_sapisidhash(ORIGIN) {
                header_owned.push(("Authorization", sapi_hdr));
            }
        }

        let headers: Vec<(&str, &str)> =
            header_owned.iter().map(|(k, v)| (*k, v.as_str())).collect();

        let body = serde_json::to_string(payload)?;
        let resp = self.transport.post_json(url, &headers, &body)?;
        check_response_safety(resp.status, &resp.body)?;
        let parsed: Value = serde_json::from_str(&resp.body)?;
        Ok(parsed)
    }

    fn fetch_browse_feed(
        &self,
        namespace: &str,
        browse_id: &str,
        ttl: Duration,
    ) -> Result<HomeFeed, SourceError> {
        let cache_key = format!("{}:{browse_id}", self.auth_scope());
        if let Some(mut cached) = self.cache.get_json::<HomeFeed>(namespace, &cache_key) {
            cached.from_cache = true;
            debug!("{namespace} cache hit");
            return Ok(cached);
        }

        let payload = json!({
            "context": Self::innertube_context(),
            "browseId": browse_id,
        });
        let root = self.post_innertube(BROWSE_URL, &payload)?;
        let mut feed = parse_home_feed(&root);
        feed.from_cache = false;
        if let Err(err) = self.cache.put_json(namespace, &cache_key, ttl, &feed) {
            warn!("failed to cache {namespace}: {err}");
        }
        Ok(feed)
    }
}

impl<T: HttpTransport> MusicSource for YtmClient<T> {
    fn search(&self, query: &str) -> Result<SearchResults, SourceError> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Err(SourceError::InvalidInput(
                "search query cannot be empty".to_string(),
            ));
        }
        let cache_key = format!("v2:{}:{}", self.auth_scope(), trimmed.to_ascii_lowercase());
        if let Some(mut cached) = self.cache.get_json::<SearchResults>("search", &cache_key) {
            cached.from_cache = true;
            debug!("search cache hit for `{trimmed}`");
            return Ok(cached);
        }

        let payload = json!({
            "context": Self::innertube_context(),
            "query": trimmed,
        });
        let root = self.post_innertube(SEARCH_URL, &payload)?;
        let mut results = parse_search_results(&root);

        if results.tracks.is_empty() || results.tracks.iter().any(|t| t.duration_secs.is_none()) {
            let songs_payload = json!({
                "context": Self::innertube_context(),
                "query": trimmed,
                "params": SONGS_SEARCH_PARAMS,
            });
            match self.post_innertube_with_limiter(
                SEARCH_URL,
                &songs_payload,
                &self.search_enrich_limiter,
            ) {
                Ok(songs_root) => {
                    let songs_results = parse_search_results(&songs_root);
                    if !songs_results.tracks.is_empty() {
                        results.tracks = merge_search_tracks(results.tracks, songs_results.tracks);
                    }
                }
                Err(err @ (SourceError::RateLimited | SourceError::BlockedByChallenge(_))) => {
                    return Err(err);
                }
                Err(err) => {
                    debug!("songs-filtered search enrichment skipped: {err}");
                }
            }
        }

        results.from_cache = false;
        if let Err(err) = self
            .cache
            .put_json("search", &cache_key, SEARCH_CACHE_TTL, &results)
        {
            warn!("failed to cache search results: {err}");
        }
        Ok(results)
    }

    fn get_home(&self) -> Result<HomeFeed, SourceError> {
        self.fetch_browse_feed("home", "FEmusic_home", HOME_CACHE_TTL)
    }

    fn get_explore(&self) -> Result<HomeFeed, SourceError> {
        self.fetch_browse_feed("explore", "FEmusic_explore", EXPLORE_CACHE_TTL)
    }

    fn get_library_playlists(&self) -> Result<Vec<PlaylistSummary>, SourceError> {
        self.require_auth()?;
        if let Some(cached) = self
            .cache
            .get_json::<Vec<PlaylistSummary>>("library", "playlists")
        {
            debug!("library playlists cache hit");
            return Ok(cached);
        }

        let payload = json!({
            "context": Self::innertube_context(),
            "browseId": "FEmusic_liked_playlists",
        });
        let root = self.post_innertube(BROWSE_URL, &payload)?;
        let playlists = parse_library_playlists(&root);
        if let Err(err) = self
            .cache
            .put_json("library", "playlists", LIBRARY_CACHE_TTL, &playlists)
        {
            warn!("failed to cache library playlists: {err}");
        }
        Ok(playlists)
    }

    fn get_liked_songs(&self) -> Result<PlaylistDetail, SourceError> {
        self.require_auth()?;
        if let Some(cached) = self
            .cache
            .get_json::<PlaylistDetail>("library", "liked_songs")
        {
            debug!("liked songs cache hit");
            return Ok(cached);
        }

        let payload = json!({
            "context": Self::innertube_context(),
            "browseId": "FEmusic_liked_videos",
        });
        let root = self.post_innertube(BROWSE_URL, &payload)?;
        let detail = parse_playlist_detail("LM", "Liked Songs", &root);
        if let Err(err) = self
            .cache
            .put_json("library", "liked_songs", LIBRARY_CACHE_TTL, &detail)
        {
            warn!("failed to cache liked songs: {err}");
        }
        Ok(detail)
    }

    fn get_history(&self) -> Result<Vec<TrackSummary>, SourceError> {
        self.require_auth()?;
        if let Some(cached) = self
            .cache
            .get_json::<Vec<TrackSummary>>("library", "history")
        {
            debug!("history cache hit");
            return Ok(cached);
        }

        let payload = json!({
            "context": Self::innertube_context(),
            "browseId": "FEmusic_history",
        });
        let root = self.post_innertube(BROWSE_URL, &payload)?;
        let tracks = parse_search_results(&root).tracks;
        if let Err(err) = self
            .cache
            .put_json("library", "history", HISTORY_CACHE_TTL, &tracks)
        {
            warn!("failed to cache history: {err}");
        }
        Ok(tracks)
    }

    fn get_track(&self, id: &TrackId) -> Result<TrackDetail, SourceError> {
        let trimmed = id.0.trim();
        if trimmed.is_empty() {
            return Err(SourceError::InvalidInput(
                "track id cannot be empty".to_string(),
            ));
        }
        let cache_key = format!("{}:{trimmed}", self.auth_scope());
        if let Some(cached) = self.cache.get_json::<TrackDetail>("tracks", &cache_key) {
            debug!("track cache hit for `{trimmed}`");
            return Ok(cached);
        }

        let payload = json!({
            "context": Self::innertube_context(),
            "videoId": trimmed,
        });
        let root = self.post_innertube(PLAYER_URL, &payload)?;
        let detail = parse_track_detail(trimmed, &root)?;
        if let Err(err) = self
            .cache
            .put_json("tracks", &cache_key, METADATA_CACHE_TTL, &detail)
        {
            warn!("failed to cache track metadata: {err}");
        }
        Ok(detail)
    }

    fn get_album(&self, id: &AlbumId) -> Result<AlbumDetail, SourceError> {
        let trimmed = id.0.trim();
        if trimmed.is_empty() {
            return Err(SourceError::InvalidInput(
                "album id cannot be empty".to_string(),
            ));
        }
        if let Some(cached) = self.cache.get_json::<AlbumDetail>("albums", trimmed) {
            debug!("album cache hit for `{trimmed}`");
            return Ok(cached);
        }

        let payload = json!({
            "context": Self::innertube_context(),
            "browseId": trimmed,
        });
        let root = self.post_innertube(BROWSE_URL, &payload)?;
        let detail = parse_album_detail(trimmed, &root)?;
        if let Err(err) = self
            .cache
            .put_json("albums", trimmed, METADATA_CACHE_TTL, &detail)
        {
            warn!("failed to cache album metadata: {err}");
        }
        Ok(detail)
    }

    fn get_artist(&self, id: &ArtistId) -> Result<ArtistDetail, SourceError> {
        let trimmed = id.0.trim();
        if trimmed.is_empty() {
            return Err(SourceError::InvalidInput(
                "artist id cannot be empty".to_string(),
            ));
        }
        if let Some(cached) = self.cache.get_json::<ArtistDetail>("artists", trimmed) {
            debug!("artist cache hit for `{trimmed}`");
            return Ok(cached);
        }

        let payload = json!({
            "context": Self::innertube_context(),
            "browseId": trimmed,
        });
        let root = self.post_innertube(BROWSE_URL, &payload)?;
        let detail = parse_artist_detail(trimmed, &root)?;
        if let Err(err) = self
            .cache
            .put_json("artists", trimmed, METADATA_CACHE_TTL, &detail)
        {
            warn!("failed to cache artist metadata: {err}");
        }
        Ok(detail)
    }

    fn get_playlist(&self, id: &PlaylistId) -> Result<PlaylistDetail, SourceError> {
        let trimmed = id.0.trim();
        if trimmed.is_empty() {
            return Err(SourceError::InvalidInput(
                "playlist id cannot be empty".to_string(),
            ));
        }
        let browse_id = normalize_playlist_browse_id(trimmed);
        let cache_key = format!("{}:{browse_id}", self.auth_scope());
        if let Some(cached) = self
            .cache
            .get_json::<PlaylistDetail>("playlists", &cache_key)
        {
            debug!("playlist cache hit for `{browse_id}`");
            return Ok(cached);
        }

        let payload = json!({
            "context": Self::innertube_context(),
            "browseId": browse_id,
        });
        let root = self.post_innertube(BROWSE_URL, &payload)?;
        let detail = parse_playlist_detail(trimmed, "Playlist", &root);
        if let Err(err) = self
            .cache
            .put_json("playlists", &cache_key, LIBRARY_CACHE_TTL, &detail)
        {
            warn!("failed to cache playlist metadata: {err}");
        }
        Ok(detail)
    }

    fn get_radio_queue(&self, seed_track: &TrackId) -> Result<Vec<TrackSummary>, SourceError> {
        let trimmed = seed_track.0.trim();
        if trimmed.is_empty() {
            return Err(SourceError::InvalidInput(
                "seed track id cannot be empty".to_string(),
            ));
        }
        let cache_key = format!("{}:{trimmed}", self.auth_scope());
        if let Some(cached) = self
            .cache
            .get_json::<Vec<TrackSummary>>("radio", &cache_key)
        {
            debug!("radio cache hit for `{trimmed}`");
            return Ok(cached);
        }

        let playlist_id = format!("RDAMVM{trimmed}");
        let payload = json!({
            "context": Self::innertube_context(),
            "videoId": trimmed,
            "playlistId": playlist_id,
            "enablePersistentPlaylistPanel": true,
            "isAudioOnly": true,
        });
        let root = self.post_innertube(NEXT_URL, &payload)?;
        let mut tracks = parse_radio_tracks(&root);
        if tracks.is_empty() || (tracks.len() == 1 && tracks[0].id.0 == trimmed) {
            let mix_payload = json!({
                "context": Self::innertube_context(),
                "videoId": trimmed,
                "playlistId": format!("RD{trimmed}"),
                "enablePersistentPlaylistPanel": true,
                "isAudioOnly": true,
            });
            if let Ok(mix_root) = self.post_innertube(NEXT_URL, &mix_payload) {
                let mix_tracks = parse_radio_tracks(&mix_root);
                if !mix_tracks.is_empty() {
                    tracks = mix_tracks;
                }
            }
        }
        if !tracks.is_empty() {
            if let Err(err) = self
                .cache
                .put_json("radio", &cache_key, RADIO_CACHE_TTL, &tracks)
            {
                warn!("failed to cache radio queue: {err}");
            }
        }
        Ok(tracks)
    }

    fn set_like_status(&self, id: &TrackId, status: LikeStatus) -> Result<(), SourceError> {
        self.require_auth()?;
        let trimmed = id.0.trim();
        if trimmed.is_empty() {
            return Err(SourceError::InvalidInput(
                "track id cannot be empty".to_string(),
            ));
        }

        let endpoint = match status {
            LikeStatus::Liked => LIKE_URL,
            LikeStatus::Indifferent => REMOVELIKE_URL,
        };
        let payload = json!({
            "context": Self::innertube_context(),
            "target": {
                "videoId": trimmed,
            }
        });
        let _ = self.post_innertube(endpoint, &payload)?;
        self.cache.remove_json("library", "liked_songs");
        Ok(())
    }

    fn fetch_cover_art(&self, url: &str) -> Result<Vec<u8>, SourceError> {
        let trimmed = url.trim();
        if trimmed.is_empty() {
            return Err(SourceError::InvalidInput(
                "cover URL cannot be empty".to_string(),
            ));
        }
        if let Some(cached) = self.cache.get_bytes("covers", trimmed, COVER_CACHE_TTL) {
            debug!("cover cache hit");
            return Ok(cached);
        }

        self.cover_limiter.acquire();
        let resp = self
            .transport
            .get_bytes(trimmed, &[("Referer", "https://music.youtube.com/")])?;
        if resp.status == 429 {
            return Err(SourceError::RateLimited);
        }
        if !(200..300).contains(&resp.status) {
            return Err(SourceError::Http(format!(
                "cover download failed with HTTP {}",
                resp.status
            )));
        }
        if let Err(err) = self.cache.put_bytes("covers", trimmed, &resp.bytes) {
            warn!("failed to cache cover bytes: {err}");
        }
        Ok(resp.bytes)
    }

    fn get_track_lyrics(&self, id: &TrackId) -> Result<Option<String>, SourceError> {
        let trimmed = id.0.trim();
        if trimmed.is_empty() {
            return Err(SourceError::InvalidInput(
                "track id cannot be empty".to_string(),
            ));
        }
        if let Some(cached) = self.cache.get_json::<Option<String>>("lyrics", trimmed) {
            debug!("ytm lyrics cache hit for `{trimmed}`");
            return Ok(cached);
        }

        let next_payload = json!({
            "context": Self::innertube_context(),
            "videoId": trimmed,
            "isAudioOnly": true,
        });
        let next_root = self.post_innertube(NEXT_URL, &next_payload)?;
        let Some(browse_id) = find_lyrics_browse_id(&next_root) else {
            let _ = self
                .cache
                .put_json("lyrics", trimmed, METADATA_CACHE_TTL, &None::<String>);
            return Ok(None);
        };

        let browse_payload = json!({
            "context": Self::innertube_context(),
            "browseId": browse_id,
        });
        let browse_root = self.post_innertube(BROWSE_URL, &browse_payload)?;
        let lyrics = extract_description_lyrics(&browse_root);
        if let Err(err) = self
            .cache
            .put_json("lyrics", trimmed, METADATA_CACHE_TTL, &lyrics)
        {
            warn!("failed to cache ytm plain lyrics: {err}");
        }
        Ok(lyrics)
    }

    fn resolve_counterpart(
        &self,
        id: &TrackId,
        title: Option<&str>,
        artist: Option<&str>,
        duration_secs: Option<u32>,
    ) -> Result<Option<TrackCounterpart>, SourceError> {
        let trimmed = id.0.trim();
        if trimmed.is_empty() {
            return Err(SourceError::InvalidInput(
                "track id cannot be empty".to_string(),
            ));
        }

        let cache_key = format!("{}:{trimmed}", self.auth_scope());
        if let Some(cached) = self
            .cache
            .get_json::<Option<TrackCounterpart>>("counterparts", &cache_key)
        {
            debug!("counterpart cache hit for `{trimmed}`");
            return Ok(cached);
        }

        let playlist_id = format!("RDAMVM{trimmed}");
        let next_payload = json!({
            "context": Self::innertube_context(),
            "videoId": trimmed,
            "playlistId": playlist_id,
            "enablePersistentPlaylistPanel": true,
            "isAudioOnly": true,
        });
        let next_root = self.post_innertube(NEXT_URL, &next_payload)?;
        let mut result = parse_counterpart_from_next(trimmed, &next_root);

        if result.is_none() {
            if let Some(raw_title) = title.map(str::trim).filter(|t| !t.is_empty()) {
                let query = match artist.map(str::trim).filter(|a| !a.is_empty()) {
                    Some(a) => format!("{raw_title} {a}"),
                    None => raw_title.to_string(),
                };
                let search_payload = json!({
                    "context": Self::innertube_context(),
                    "query": query,
                    "params": VIDEO_SEARCH_PARAMS,
                });
                let search_root = self.post_innertube(SEARCH_URL, &search_payload)?;
                let candidates = parse_search_results(&search_root).tracks;
                if let Some(mv_id) = pick_best_music_video_candidate(
                    trimmed,
                    raw_title,
                    artist,
                    duration_secs,
                    &candidates,
                ) {
                    result = Some(TrackCounterpart {
                        source_id: trimmed.to_string(),
                        video_id: Some(mv_id),
                        audio_id: Some(trimmed.to_string()),
                        via: "video_search".to_string(),
                    });
                }
            }
        }

        if let Err(err) =
            self.cache
                .put_json("counterparts", &cache_key, COUNTERPART_CACHE_TTL, &result)
        {
            warn!("failed to cache track counterpart: {err}");
        }
        Ok(result)
    }
}

/// Extracts paired `ATV` <-> `OMV` video IDs from InnerTube `/youtubei/v1/next` `playlistPanelVideoWrapperRenderer`.
pub fn parse_counterpart_from_next(
    target_video_id: &str,
    root: &Value,
) -> Option<TrackCounterpart> {
    let trimmed = target_video_id.trim();
    if trimmed.is_empty() {
        return None;
    }
    find_counterpart_wrapper(trimmed, root)
}

fn find_counterpart_wrapper(target_video_id: &str, val: &Value) -> Option<TrackCounterpart> {
    match val {
        Value::Object(map) => {
            if let Some(wrapper) = map.get("playlistPanelVideoWrapperRenderer") {
                if let Some(cp) = parse_wrapper_renderer(target_video_id, wrapper) {
                    return Some(cp);
                }
            }
            for child in map.values() {
                if let Some(found) = find_counterpart_wrapper(target_video_id, child) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(items) => items
            .iter()
            .find_map(|item| find_counterpart_wrapper(target_video_id, item)),
        _ => None,
    }
}

fn extract_panel_video_id_and_type(renderer: &Value) -> Option<(String, Option<&str>)> {
    let vid = renderer
        .get("videoId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let mv_type = renderer
        .get("navigationEndpoint")
        .and_then(|n| n.get("watchEndpoint"))
        .and_then(|w| w.get("watchEndpointMusicSupportedConfigs"))
        .and_then(|c| c.get("watchEndpointMusicConfig"))
        .and_then(|m| m.get("musicVideoType"))
        .and_then(Value::as_str);
    Some((vid.to_string(), mv_type))
}

fn parse_wrapper_renderer(target_video_id: &str, wrapper: &Value) -> Option<TrackCounterpart> {
    let primary_renderer = wrapper
        .get("primaryRenderer")
        .and_then(|p| p.get("playlistPanelVideoRenderer"))?;
    let (primary_id, primary_type) = extract_panel_video_id_and_type(primary_renderer)?;

    let counterparts = wrapper.get("counterpart")?.as_array()?;
    for entry in counterparts {
        let Some(cp_renderer) = entry
            .get("counterpartRenderer")
            .and_then(|c| c.get("playlistPanelVideoRenderer"))
        else {
            continue;
        };
        let Some((cp_id, cp_type)) = extract_panel_video_id_and_type(cp_renderer) else {
            continue;
        };
        if primary_id == cp_id {
            continue;
        }
        if primary_id != target_video_id && cp_id != target_video_id {
            continue;
        }

        let primary_is_video = matches!(
            primary_type,
            Some("MUSIC_VIDEO_TYPE_OMV" | "MUSIC_VIDEO_TYPE_UGC")
        );
        let cp_is_audio = matches!(cp_type, Some("MUSIC_VIDEO_TYPE_ATV"));

        let (audio_id, video_id) = if primary_is_video || cp_is_audio {
            (Some(cp_id), Some(primary_id))
        } else {
            (Some(primary_id), Some(cp_id))
        };

        return Some(TrackCounterpart {
            source_id: target_video_id.to_string(),
            video_id,
            audio_id,
            via: "counterpart_renderer".to_string(),
        });
    }
    None
}

/// Scores YouTube Music `Videos` search candidates to pick the Official Music Video (`OMV`) for a song.
pub fn pick_best_music_video_candidate(
    source_id: &str,
    title: &str,
    artist: Option<&str>,
    duration_secs: Option<u32>,
    candidates: &[TrackSummary],
) -> Option<String> {
    let clean_source_title = strip_title_brackets(title);
    let source_title_lower = clean_source_title.to_lowercase();
    let raw_source_lower = title.to_lowercase();
    let source_tokens = normalize_tokens(&clean_source_title);
    let artist_tokens = artist
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .map(normalize_tokens)
        .unwrap_or_default();

    let mut best: Option<(i32, String)> = None;

    for (idx, cand) in candidates.iter().enumerate() {
        let cand_id = cand.id.0.trim();
        if cand_id.is_empty() || cand_id == source_id {
            continue;
        }

        let cand_title_lower = cand.title.to_lowercase();
        let cand_tokens = normalize_tokens(&cand.title);

        let title_overlap = count_token_overlap(&source_tokens, &cand_tokens);
        let title_substring = !source_title_lower.is_empty()
            && (cand_title_lower.contains(&source_title_lower)
                || source_title_lower.contains(&cand_title_lower));

        if title_overlap == 0 && !title_substring {
            continue;
        }

        let mut score: i32 = 0;

        if !source_tokens.is_empty() {
            let ratio_pts = ((title_overlap * 45) / source_tokens.len()).min(45) as i32;
            score += ratio_pts;
        } else if title_substring {
            score += 35;
        }

        if !artist_tokens.is_empty() {
            let cand_artist_text = format!("{} {}", cand.artists.join(" "), cand.title);
            let cand_artist_tokens = normalize_tokens(&cand_artist_text);
            let artist_overlap = count_token_overlap(&artist_tokens, &cand_artist_tokens);
            if artist_overlap > 0 {
                score += 35;
            }
        }

        if cand_title_lower.contains("official music video") {
            score += 30;
        } else if cand_title_lower.contains("official video") {
            score += 24;
        } else if cand_title_lower.contains("music video")
            || cand_title_lower.contains(" mv")
            || cand_title_lower.contains("(mv)")
            || cand_title_lower.contains("[mv]")
            || cand_title_lower.contains("m/v")
        {
            score += 16;
        }

        let negative_rules: &[(&[&str], i32)] = &[
            (&["lyric", "lyrics"], -45),
            (&["official audio", "audio"], -35),
            (&["cover"], -30),
            (
                &[
                    "karaoke",
                    "reaction",
                    "sped up",
                    "slowed",
                    "nightcore",
                    "shorts",
                ],
                -40,
            ),
            (&["live"], -25),
            (&["remix"], -25),
        ];

        for (keywords, penalty) in negative_rules {
            let cand_has = keywords.iter().any(|kw| cand_title_lower.contains(kw));
            let source_has = keywords.iter().any(|kw| raw_source_lower.contains(kw));
            if cand_has && !source_has {
                score += *penalty;
            }
        }

        if let (Some(src_dur), Some(cand_dur)) = (duration_secs, cand.duration_secs) {
            let diff = i64::from(cand_dur) - i64::from(src_dur);
            if (-25..=120).contains(&diff) {
                score += 20;
            } else if !(-45..=240).contains(&diff) {
                score -= 60;
            }
        }

        score += 10 - (idx.min(10) as i32);

        if score >= 30 {
            let replace = match best {
                Some((best_score, _)) => score > best_score,
                None => true,
            };
            if replace {
                best = Some((score, cand_id.to_string()));
            }
        }
    }

    best.map(|(_, id)| id)
}

fn strip_title_brackets(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    let mut paren_depth = 0u32;
    let mut bracket_depth = 0u32;
    for ch in title.chars() {
        match ch {
            '(' => paren_depth += 1,
            ')' => paren_depth = paren_depth.saturating_sub(1),
            '[' => bracket_depth += 1,
            ']' => bracket_depth = bracket_depth.saturating_sub(1),
            _ if paren_depth == 0 && bracket_depth == 0 => out.push(ch),
            _ => {}
        }
    }
    let trimmed = out.trim();
    if trimmed.is_empty() {
        title.trim().to_string()
    } else {
        trimmed.to_string()
    }
}

fn normalize_tokens(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                current.push(lc);
            }
        } else if !current.is_empty() {
            if !tokens.contains(&current) {
                tokens.push(std::mem::take(&mut current));
            } else {
                current.clear();
            }
        }
    }
    if !current.is_empty() && !tokens.contains(&current) {
        tokens.push(current);
    }
    tokens
}

fn count_token_overlap(a: &[String], b: &[String]) -> usize {
    a.iter().filter(|tok| b.contains(tok)).count()
}

fn find_lyrics_browse_id(val: &Value) -> Option<String> {
    match val {
        Value::Object(map) => {
            if let Some(browse_id) = map.get("browseId").and_then(Value::as_str) {
                if browse_id.starts_with("MPLYt") {
                    return Some(browse_id.to_string());
                }
            }
            for child in map.values() {
                if let Some(found) = find_lyrics_browse_id(child) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(items) => items.iter().find_map(find_lyrics_browse_id),
        _ => None,
    }
}

fn extract_description_lyrics(val: &Value) -> Option<String> {
    match val {
        Value::Object(map) => {
            if let Some(shelf) = map.get("musicDescriptionShelfRenderer") {
                if let Some(runs) = shelf
                    .get("description")
                    .and_then(|d| d.get("runs"))
                    .and_then(Value::as_array)
                {
                    let mut text = String::new();
                    for run in runs {
                        if let Some(part) = run.get("text").and_then(Value::as_str) {
                            text.push_str(part);
                        }
                    }
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        return Some(trimmed.to_string());
                    }
                }
            }
            for child in map.values() {
                if let Some(found) = extract_description_lyrics(child) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(items) => items.iter().find_map(extract_description_lyrics),
        _ => None,
    }
}

fn normalize_playlist_browse_id(raw: &str) -> String {
    if raw.starts_with("VL") || raw.starts_with("FE") || raw.starts_with("MPREb_") {
        raw.to_string()
    } else {
        format!("VL{raw}")
    }
}

fn check_response_safety(status: u16, body: &str) -> Result<(), SourceError> {
    if status == 429 {
        return Err(SourceError::RateLimited);
    }
    let lower = body.to_ascii_lowercase();
    if status == 403
        || status == 503
        || lower.contains("google.com/sorry")
        || lower.contains("captcha")
        || lower.contains("not a bot")
    {
        return Err(SourceError::BlockedByChallenge(format!(
            "HTTP {status} / verification challenge detected"
        )));
    }
    if !(200..300).contains(&status) {
        return Err(SourceError::Http(format!(
            "InnerTube returned HTTP {status}"
        )));
    }
    Ok(())
}

/// Parses `"3:45"` or `"1:02:05"` duration strings into total seconds.
pub fn parse_duration_secs(text: &str) -> Option<u32> {
    let trimmed = text.trim();
    let mut parts = trimmed.split(':');
    let first = parts.next()?.parse::<u32>().ok()?;
    let second = parts.next()?.parse::<u32>().ok()?;
    if let Some(third_raw) = parts.next() {
        if parts.next().is_some() {
            return None;
        }
        let third = third_raw.parse::<u32>().ok()?;
        Some(first * 3600 + second * 60 + third)
    } else {
        Some(first * 60 + second)
    }
}

/// Parses spoken durations from accessibility labels (`"3 minutes, 45 seconds"`, `"1 giờ 2 phút 5 giây"`, or embedded `"3:45"`).
pub fn parse_spoken_duration_secs(label: &str) -> Option<u32> {
    for token in label.split(|c: char| !c.is_ascii_digit() && c != ':') {
        if token.contains(':') {
            if let Some(secs) = parse_duration_secs(token) {
                return Some(secs);
            }
        }
    }

    let tokens: Vec<String> = label
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_lowercase())
        .collect();

    let mut hours = 0u32;
    let mut mins = 0u32;
    let mut secs = 0u32;
    let mut found_unit = false;

    for pair in tokens.windows(2) {
        let Ok(num) = pair[0].parse::<u32>() else {
            continue;
        };
        let unit = pair[1].as_str();
        if matches!(unit, "giờ" | "tiếng" | "hour" | "hours" | "hr" | "hrs") {
            hours = num;
            found_unit = true;
        } else if matches!(unit, "phút" | "minute" | "minutes" | "min" | "mins") {
            mins = num;
            found_unit = true;
        } else if matches!(unit, "giây" | "second" | "seconds" | "sec" | "secs") {
            secs = num;
            found_unit = true;
        }
    }

    found_unit.then_some(hours * 3600 + mins * 60 + secs)
}

fn extract_accessibility_duration(val: Option<&Value>) -> Option<u32> {
    let label = val?
        .get("accessibility")?
        .get("accessibilityData")?
        .get("label")?
        .as_str()?;
    parse_spoken_duration_secs(label)
}

fn extract_duration_from_item_fallback(item: &Value) -> Option<u32> {
    if let Some(overlays) = item.get("thumbnailOverlays").and_then(Value::as_array) {
        for overlay in overlays {
            if let Some(renderer) = overlay.get("thumbnailOverlayTimeStatusRenderer") {
                let text = collect_runs_text(renderer.get("text"));
                if let Some(secs) = parse_duration_secs(&text) {
                    return Some(secs);
                }
                if let Some(secs) = extract_accessibility_duration(renderer.get("text")) {
                    return Some(secs);
                }
            }
        }
    }

    if let Some(cols) = item.get("flexColumns").and_then(Value::as_array) {
        for col in cols {
            if let Some(secs) = extract_accessibility_duration(
                col.get("musicResponsiveListItemFlexColumnRenderer")
                    .and_then(|r| r.get("text")),
            ) {
                return Some(secs);
            }
        }
    }

    if let Some(cols) = item.get("fixedColumns").and_then(Value::as_array) {
        for col in cols {
            if let Some(secs) = extract_accessibility_duration(
                col.get("musicResponsiveListItemFixedColumnRenderer")
                    .and_then(|r| r.get("text")),
            ) {
                return Some(secs);
            }
        }
    }

    extract_accessibility_duration(Some(item))
}

fn extract_two_row_card_duration(val: Option<&Value>) -> Option<u32> {
    let val = val?;
    let joined = collect_runs_text(Some(val));
    if let Some(secs) = parse_duration_secs(&joined) {
        return Some(secs);
    }
    if let Some(runs) = val.get("runs").and_then(Value::as_array) {
        for run in runs {
            if let Some(text) = run.get("text").and_then(Value::as_str) {
                if let Some(secs) = parse_duration_secs(text) {
                    return Some(secs);
                }
            }
        }
    }
    None
}

/// Combines top unfiltered search hits with `Songs`-filtered hits so track rows
/// have complete durations, album refs, and square artwork.
fn merge_search_tracks(
    unfiltered: Vec<TrackSummary>,
    songs_only: Vec<TrackSummary>,
) -> Vec<TrackSummary> {
    use std::collections::{HashMap, HashSet};

    let songs_by_id: HashMap<String, &TrackSummary> =
        songs_only.iter().map(|s| (s.id.0.clone(), s)).collect();

    let mut seen: HashSet<String> = HashSet::new();
    let mut merged: Vec<TrackSummary> = Vec::with_capacity(unfiltered.len() + songs_only.len());
    let mut deferred_without_duration: Vec<TrackSummary> = Vec::new();

    for mut track in unfiltered {
        if let Some(song_meta) = songs_by_id.get(&track.id.0) {
            if track.duration_secs.is_none() {
                track.duration_secs = song_meta.duration_secs;
            }
            if track.album.is_none() {
                track.album = song_meta.album.clone();
            }
            if track.artists.is_empty() && !song_meta.artists.is_empty() {
                track.artists = song_meta.artists.clone();
                track.artist_refs = song_meta.artist_refs.clone();
            }
            if song_meta.thumbnails.len() > track.thumbnails.len() {
                track.thumbnails = song_meta.thumbnails.clone();
            }
        }
        if track.duration_secs.is_some() {
            if seen.insert(track.id.0.clone()) {
                merged.push(track);
            }
        } else {
            deferred_without_duration.push(track);
        }
    }

    for song in songs_only {
        if seen.insert(song.id.0.clone()) {
            merged.push(song);
        }
    }

    if merged.len() < 8 {
        for track in deferred_without_duration {
            if seen.insert(track.id.0.clone()) {
                merged.push(track);
            }
        }
    }

    merged
}

fn collect_runs_text(val: Option<&Value>) -> String {
    let Some(runs) = val.and_then(|v| v.get("runs")).and_then(Value::as_array) else {
        return val
            .and_then(|v| v.get("simpleText"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
    };
    let mut out = String::new();
    for run in runs {
        if let Some(text) = run.get("text").and_then(Value::as_str) {
            out.push_str(text);
        }
    }
    out.trim().to_string()
}

fn parse_thumbnails(val: Option<&Value>) -> Vec<Thumbnail> {
    let Some(arr) = val
        .and_then(|v| {
            v.get("musicThumbnailRenderer")
                .and_then(|m| m.get("thumbnail"))
                .and_then(|t| t.get("thumbnails"))
                .or_else(|| v.get("thumbnails"))
        })
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };

    arr.iter()
        .filter_map(|item| {
            let url = item.get("url").and_then(Value::as_str)?.trim();
            if url.is_empty() {
                return None;
            }
            let width = item
                .get("width")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok());
            let height = item
                .get("height")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok());
            Some(Thumbnail {
                url: url.to_string(),
                width,
                height,
            })
        })
        .collect()
}

fn parse_flex_column_runs(item: &Value, index: usize) -> Option<&Vec<Value>> {
    item.get("flexColumns")?
        .as_array()?
        .get(index)?
        .get("musicResponsiveListItemFlexColumnRenderer")?
        .get("text")?
        .get("runs")?
        .as_array()
}

fn extract_browse_id_from_run(run: &Value) -> Option<String> {
    run.get("navigationEndpoint")?
        .get("browseEndpoint")?
        .get("browseId")?
        .as_str()
        .map(str::to_string)
}

fn extract_video_id_from_item(item: &Value) -> Option<String> {
    if let Some(vid) = item
        .get("playlistItemData")
        .and_then(|p| p.get("videoId"))
        .and_then(Value::as_str)
    {
        return Some(vid.to_string());
    }
    item.get("overlay")
        .and_then(|o| o.get("musicItemThumbnailOverlayRenderer"))
        .and_then(|o| o.get("content"))
        .and_then(|c| c.get("musicPlayButtonRenderer"))
        .and_then(|p| p.get("playNavigationEndpoint"))
        .and_then(|n| n.get("watchEndpoint"))
        .and_then(|w| w.get("videoId"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn extract_artist_runs(
    runs: &[Value],
    artists: &mut Vec<String>,
    artist_refs: &mut Vec<ArtistRef>,
    album: &mut Option<AlbumRef>,
    duration_secs: &mut Option<u32>,
    allow_unlinked_artist: bool,
) {
    for run in runs {
        let text = run.get("text").and_then(Value::as_str).unwrap_or("").trim();
        if text.is_empty() || text == "•" || text == "," || text == "&" {
            continue;
        }
        if let Some(secs) = parse_duration_secs(text) {
            if duration_secs.is_none() {
                *duration_secs = Some(secs);
            }
            continue;
        }
        if let Some(browse_id) = extract_browse_id_from_run(run) {
            if browse_id.starts_with("MPREb_") {
                if album.is_none() {
                    *album = Some(AlbumRef {
                        id: Some(AlbumId(browse_id)),
                        title: text.to_string(),
                    });
                }
            } else if is_artist_browse_id(&browse_id) && !artists.iter().any(|a| a == text) {
                artists.push(text.to_string());
                artist_refs.push(ArtistRef {
                    id: Some(ArtistId(browse_id)),
                    name: text.to_string(),
                });
            }
        } else if allow_unlinked_artist && is_likely_artist_label(text) && artists.is_empty() {
            artists.push(text.to_string());
            artist_refs.push(ArtistRef {
                id: None,
                name: text.to_string(),
            });
        }
    }
}

fn is_artist_browse_id(id: &str) -> bool {
    id.starts_with("UC") || id.starts_with("MPLAUC")
}

fn is_likely_artist_label(text: &str) -> bool {
    if matches!(
        text,
        "Song"
            | "Video"
            | "Single"
            | "EP"
            | "Album"
            | "Artist"
            | "Playlist"
            | "Episode"
            | "Podcast"
            | "Profile"
            | "Bài hát"
            | "Nghệ sĩ"
            | "Đĩa đơn"
            | "Danh sách phát"
    ) {
        return false;
    }
    if text.len() == 4 && text.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    let lower = text.to_ascii_lowercase();
    !(lower.ends_with("plays")
        || lower.ends_with("views")
        || lower.ends_with("subscribers")
        || text.ends_with("lượt xem")
        || text.ends_with("lượt phát"))
}

fn parse_list_item_metadata(
    item: &Value,
) -> (Vec<String>, Vec<ArtistRef>, Option<AlbumRef>, Option<u32>) {
    let mut artists = Vec::new();
    let mut artist_refs = Vec::new();
    let mut album = None;
    let mut duration_secs = None;

    let flex_len = item
        .get("flexColumns")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);

    for idx in 1..flex_len {
        if let Some(runs) = parse_flex_column_runs(item, idx) {
            if artists.is_empty() {
                extract_artist_runs(
                    runs,
                    &mut artists,
                    &mut artist_refs,
                    &mut album,
                    &mut duration_secs,
                    idx == 1,
                );
            } else {
                let mut ignored_names = Vec::new();
                let mut ignored_refs = Vec::new();
                extract_artist_runs(
                    runs,
                    &mut ignored_names,
                    &mut ignored_refs,
                    &mut album,
                    &mut duration_secs,
                    false,
                );
            }
        }
    }

    if duration_secs.is_none() {
        if let Some(fixed) = item.get("fixedColumns").and_then(Value::as_array) {
            for col in fixed {
                let text = collect_runs_text(
                    col.get("musicResponsiveListItemFixedColumnRenderer")
                        .and_then(|r| r.get("text")),
                );
                if let Some(secs) = parse_duration_secs(&text) {
                    duration_secs = Some(secs);
                    break;
                }
            }
        }
    }

    if duration_secs.is_none() {
        duration_secs = extract_duration_from_item_fallback(item);
    }

    (artists, artist_refs, album, duration_secs)
}

fn classify_list_item(
    item: &Value,
    tracks: &mut Vec<TrackSummary>,
    albums: &mut Vec<AlbumSummary>,
    artists: &mut Vec<ArtistSummary>,
) {
    classify_list_item_with_context(item, None, tracks, albums, artists);
}

fn classify_list_item_with_context(
    item: &Value,
    inherited_artist: Option<&ArtistRef>,
    tracks: &mut Vec<TrackSummary>,
    albums: &mut Vec<AlbumSummary>,
    artists: &mut Vec<ArtistSummary>,
) {
    let title = parse_flex_column_runs(item, 0)
        .map(|runs| {
            runs.iter()
                .filter_map(|r| r.get("text").and_then(Value::as_str))
                .collect::<String>()
        })
        .unwrap_or_default();
    let title = title.trim().to_string();
    if title.is_empty() {
        return;
    }
    let thumbnails = parse_thumbnails(item.get("thumbnail"));

    if let Some(video_id) = extract_video_id_from_item(item) {
        let (mut artist_names, mut artist_refs, album, duration_secs) =
            parse_list_item_metadata(item);
        if artist_names.is_empty() {
            if let Some(inherited) = inherited_artist {
                artist_names.push(inherited.name.clone());
                artist_refs.push(inherited.clone());
            }
        }
        tracks.push(TrackSummary {
            id: TrackId(video_id),
            title,
            artists: artist_names,
            artist_refs,
            album,
            duration_secs,
            thumbnails,
        });
        return;
    }

    let browse_id = item
        .get("navigationEndpoint")
        .and_then(|n| n.get("browseEndpoint"))
        .and_then(|b| b.get("browseId"))
        .and_then(Value::as_str);

    let Some(browse_id) = browse_id else {
        return;
    };

    if browse_id.starts_with("MPREb_") {
        let (mut artist_names, _, _, _) = parse_list_item_metadata(item);
        if artist_names.is_empty() {
            if let Some(inherited) = inherited_artist {
                artist_names.push(inherited.name.clone());
            }
        }
        let year = parse_flex_column_runs(item, 1).and_then(|runs| {
            runs.iter()
                .filter_map(|r| r.get("text").and_then(Value::as_str))
                .map(str::trim)
                .find(|t| t.len() == 4 && t.chars().all(|c| c.is_ascii_digit()))
                .map(str::to_string)
        });
        albums.push(AlbumSummary {
            id: AlbumId(browse_id.to_string()),
            title,
            artists: artist_names,
            year,
            thumbnails,
        });
    } else if is_artist_browse_id(browse_id) {
        let subscribers = parse_flex_column_runs(item, 1).and_then(|runs| {
            runs.iter()
                .filter_map(|r| r.get("text").and_then(Value::as_str))
                .map(str::trim)
                .find(|t| t.to_ascii_lowercase().contains("subscriber"))
                .map(str::to_string)
        });
        artists.push(ArtistSummary {
            id: ArtistId(browse_id.to_string()),
            name: title,
            subscribers,
            thumbnails,
        });
    }
}

fn extract_card_shelf_artist(card: &Value) -> Option<ArtistRef> {
    let title_runs = card.get("title")?.get("runs")?.as_array()?;
    let title_text: String = title_runs
        .iter()
        .filter_map(|r| r.get("text").and_then(Value::as_str))
        .collect();
    let clean_name = title_text.trim();
    if clean_name.is_empty() {
        return None;
    }

    let title_browse_id = title_runs
        .iter()
        .find_map(extract_browse_id_from_run)
        .filter(|id| is_artist_browse_id(id));

    let subtitle_lower = collect_runs_text(card.get("subtitle")).to_lowercase();
    let looks_like_artist = title_browse_id.is_some()
        || subtitle_lower.contains("artist")
        || subtitle_lower.contains("monthly")
        || subtitle_lower.contains("subscriber")
        || subtitle_lower.contains("nghệ sĩ");

    looks_like_artist.then(|| ArtistRef {
        id: title_browse_id.map(ArtistId),
        name: clean_name.to_string(),
    })
}

fn walk_search_items<'a>(
    val: &'a Value,
    inherited_artist: Option<ArtistRef>,
    out: &mut Vec<(&'a Value, Option<ArtistRef>)>,
) {
    match val {
        Value::Object(map) => {
            if let Some(card) = map.get("musicCardShelfRenderer") {
                let card_artist = extract_card_shelf_artist(card).or(inherited_artist.clone());
                if let Some(contents) = card.get("contents") {
                    walk_search_items(contents, card_artist, out);
                }
                for (k, child) in map {
                    if k != "musicCardShelfRenderer" {
                        walk_search_items(child, inherited_artist.clone(), out);
                    }
                }
                return;
            }
            if let Some(item) = map.get("musicResponsiveListItemRenderer") {
                out.push((item, inherited_artist.clone()));
            }
            for child in map.values() {
                walk_search_items(child, inherited_artist.clone(), out);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                walk_search_items(child, inherited_artist.clone(), out);
            }
        }
        _ => {}
    }
}

fn walk_list_items<'a>(val: &'a Value, out: &mut Vec<&'a Value>) {
    match val {
        Value::Object(map) => {
            if let Some(item) = map.get("musicResponsiveListItemRenderer") {
                out.push(item);
            }
            for child in map.values() {
                walk_list_items(child, out);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                walk_list_items(child, out);
            }
        }
        _ => {}
    }
}

fn walk_two_row_items<'a>(val: &'a Value, out: &mut Vec<&'a Value>) {
    match val {
        Value::Object(map) => {
            if let Some(item) = map.get("musicTwoRowItemRenderer") {
                out.push(item);
            }
            for child in map.values() {
                walk_two_row_items(child, out);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                walk_two_row_items(child, out);
            }
        }
        _ => {}
    }
}

fn walk_shelves<'a>(val: &'a Value, out: &mut Vec<(String, &'a Value)>) {
    match val {
        Value::Object(map) => {
            if let Some(carousel) = map.get("musicCarouselShelfRenderer") {
                let title = collect_runs_text(
                    carousel
                        .get("header")
                        .and_then(|h| h.get("musicCarouselShelfBasicHeaderRenderer"))
                        .and_then(|b| b.get("title")),
                );
                out.push((title, carousel));
                return;
            }
            if let Some(shelf) = map.get("musicShelfRenderer") {
                let title = collect_runs_text(shelf.get("title"));
                out.push((title, shelf));
                return;
            }
            for child in map.values() {
                walk_shelves(child, out);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                walk_shelves(child, out);
            }
        }
        _ => {}
    }
}

fn classify_two_row_card(
    card: &Value,
    tracks: &mut Vec<TrackSummary>,
    albums: &mut Vec<AlbumSummary>,
    playlists: &mut Vec<PlaylistSummary>,
) {
    let title = collect_runs_text(card.get("title"));
    if title.is_empty() {
        return;
    }
    let subtitle = Some(collect_runs_text(card.get("subtitle"))).filter(|s| !s.is_empty());
    let thumbnails = parse_thumbnails(card.get("thumbnailRenderer"));

    if let Some(video_id) = card
        .get("navigationEndpoint")
        .and_then(|n| n.get("watchEndpoint"))
        .and_then(|w| w.get("videoId"))
        .and_then(Value::as_str)
    {
        let artists = subtitle
            .as_deref()
            .map(|s| vec![s.to_string()])
            .unwrap_or_default();
        let duration_secs = extract_two_row_card_duration(card.get("subtitle"));
        tracks.push(TrackSummary {
            id: TrackId(video_id.to_string()),
            title,
            artists,
            artist_refs: Vec::new(),
            album: None,
            duration_secs,
            thumbnails,
        });
        return;
    }

    if let Some(browse_id) = card
        .get("navigationEndpoint")
        .and_then(|n| n.get("browseEndpoint"))
        .and_then(|b| b.get("browseId"))
        .and_then(Value::as_str)
    {
        if browse_id.starts_with("MPREb_") {
            let artists = subtitle
                .as_deref()
                .map(|s| vec![s.to_string()])
                .unwrap_or_default();
            albums.push(AlbumSummary {
                id: AlbumId(browse_id.to_string()),
                title,
                artists,
                year: None,
                thumbnails,
            });
        } else if browse_id.starts_with("VL")
            || browse_id.starts_with("PL")
            || browse_id.starts_with("RDCLAK")
            || browse_id == "FEmusic_liked_videos"
            || browse_id == "LM"
        {
            playlists.push(PlaylistSummary {
                id: PlaylistId(browse_id.to_string()),
                title,
                subtitle,
                thumbnails,
            });
        }
    }
}

fn parse_home_feed(root: &Value) -> HomeFeed {
    let mut raw_shelves = Vec::new();
    walk_shelves(root, &mut raw_shelves);

    let mut sections = Vec::new();
    for (title, shelf) in raw_shelves {
        let mut tracks = Vec::new();
        let mut albums = Vec::new();
        let mut playlists = Vec::new();
        let mut dummy_artists = Vec::new();

        let mut list_items = Vec::new();
        walk_list_items(shelf, &mut list_items);
        for item in list_items {
            classify_list_item(item, &mut tracks, &mut albums, &mut dummy_artists);
        }

        let mut two_row_items = Vec::new();
        walk_two_row_items(shelf, &mut two_row_items);
        for card in two_row_items {
            classify_two_row_card(card, &mut tracks, &mut albums, &mut playlists);
        }

        if !tracks.is_empty() || !albums.is_empty() || !playlists.is_empty() {
            sections.push(HomeSection {
                title: if title.is_empty() {
                    "Đề xuất".to_string()
                } else {
                    title
                },
                tracks,
                albums,
                playlists,
            });
        }
    }

    HomeFeed {
        sections,
        from_cache: false,
    }
}

fn parse_library_playlists(root: &Value) -> Vec<PlaylistSummary> {
    let mut two_row_items = Vec::new();
    walk_two_row_items(root, &mut two_row_items);

    let mut playlists = Vec::new();
    let mut dummy_tracks = Vec::new();
    let mut dummy_albums = Vec::new();
    for card in two_row_items {
        classify_two_row_card(card, &mut dummy_tracks, &mut dummy_albums, &mut playlists);
    }

    if playlists.is_empty() {
        let mut list_items = Vec::new();
        walk_list_items(root, &mut list_items);
        for item in list_items {
            let browse_id = item
                .get("navigationEndpoint")
                .and_then(|n| n.get("browseEndpoint"))
                .and_then(|b| b.get("browseId"))
                .and_then(Value::as_str);
            if let Some(id) = browse_id {
                if id.starts_with("VL") || id.starts_with("PL") || id == "LM" {
                    let title = parse_flex_column_runs(item, 0)
                        .map(|runs| {
                            runs.iter()
                                .filter_map(|r| r.get("text").and_then(Value::as_str))
                                .collect::<String>()
                        })
                        .unwrap_or_default();
                    if !title.trim().is_empty() {
                        playlists.push(PlaylistSummary {
                            id: PlaylistId(id.to_string()),
                            title: title.trim().to_string(),
                            subtitle: None,
                            thumbnails: parse_thumbnails(item.get("thumbnail")),
                        });
                    }
                }
            }
        }
    }

    playlists
}

fn parse_playlist_detail(playlist_id: &str, fallback_title: &str, root: &Value) -> PlaylistDetail {
    let header = find_header_renderer(root);
    let title = header
        .map(|h| collect_runs_text(h.get("title")))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback_title.to_string());
    let subtitle = header
        .map(|h| collect_runs_text(h.get("subtitle")))
        .filter(|s| !s.is_empty());
    let thumbnails = header
        .map(|h| parse_thumbnails(h.get("thumbnail")))
        .unwrap_or_default();

    let mut raw_items = Vec::new();
    walk_list_items(root, &mut raw_items);
    let mut tracks = Vec::new();
    let mut dummy_albums = Vec::new();
    let mut dummy_artists = Vec::new();
    for item in raw_items {
        classify_list_item(item, &mut tracks, &mut dummy_albums, &mut dummy_artists);
    }

    PlaylistDetail {
        id: PlaylistId(playlist_id.to_string()),
        title,
        subtitle,
        thumbnails,
        tracks,
    }
}

fn walk_panel_videos<'a>(val: &'a Value, out: &mut Vec<&'a Value>) {
    match val {
        Value::Object(map) => {
            if let Some(wrapper) = map.get("playlistPanelVideoWrapperRenderer") {
                if let Some(primary) = wrapper.get("primaryRenderer") {
                    walk_panel_videos(primary, out);
                }
                return;
            }
            if let Some(item) = map.get("playlistPanelVideoRenderer") {
                out.push(item);
                return;
            }
            for child in map.values() {
                walk_panel_videos(child, out);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                walk_panel_videos(child, out);
            }
        }
        _ => {}
    }
}

fn parse_radio_tracks(root: &Value) -> Vec<TrackSummary> {
    let mut raw_panels = Vec::new();
    walk_panel_videos(root, &mut raw_panels);

    let mut tracks = Vec::new();
    let mut seen_ids = HashSet::new();
    for item in raw_panels {
        let Some(video_id) = item.get("videoId").and_then(Value::as_str).or_else(|| {
            item.get("navigationEndpoint")
                .and_then(|n| n.get("watchEndpoint"))
                .and_then(|w| w.get("videoId"))
                .and_then(Value::as_str)
        }) else {
            continue;
        };
        if !seen_ids.insert(video_id.to_string()) {
            continue;
        }
        let title = collect_runs_text(item.get("title"));
        if title.is_empty() {
            continue;
        }
        let duration_secs = item
            .get("lengthText")
            .and_then(|v| parse_duration_secs(&collect_runs_text(Some(v))));
        let thumbnails = parse_thumbnails(item.get("thumbnail"));

        let mut artists = Vec::new();
        let mut artist_refs = Vec::new();
        let mut album = None;
        if let Some(runs) = item
            .get("longBylineText")
            .or_else(|| item.get("shortBylineText"))
            .and_then(|b| b.get("runs"))
            .and_then(Value::as_array)
        {
            for run in runs {
                let text = run.get("text").and_then(Value::as_str).unwrap_or("").trim();
                if text.is_empty() || text == "•" || text == "," || text == "&" {
                    continue;
                }
                if let Some(browse_id) = extract_browse_id_from_run(run) {
                    if browse_id.starts_with("MPREb_") {
                        album = Some(AlbumRef {
                            id: Some(AlbumId(browse_id)),
                            title: text.to_string(),
                        });
                    } else if browse_id.starts_with("UC") {
                        artists.push(text.to_string());
                        artist_refs.push(ArtistRef {
                            id: Some(ArtistId(browse_id)),
                            name: text.to_string(),
                        });
                    }
                } else if artists.is_empty() {
                    artists.push(text.to_string());
                    artist_refs.push(ArtistRef {
                        id: None,
                        name: text.to_string(),
                    });
                }
            }
        }

        tracks.push(TrackSummary {
            id: TrackId(video_id.to_string()),
            title,
            artists,
            artist_refs,
            album,
            duration_secs,
            thumbnails,
        });
    }

    tracks
}

fn parse_search_results(root: &Value) -> SearchResults {
    let mut raw_items = Vec::new();
    walk_search_items(root, None, &mut raw_items);

    let mut results = SearchResults::default();
    for (item, inherited_artist) in raw_items {
        classify_list_item_with_context(
            item,
            inherited_artist.as_ref(),
            &mut results.tracks,
            &mut results.albums,
            &mut results.artists,
        );
    }
    results
}

fn parse_track_detail(requested_id: &str, root: &Value) -> Result<TrackDetail, SourceError> {
    let details = root.get("videoDetails").ok_or_else(|| {
        SourceError::Parse("missing `videoDetails` in player response".to_string())
    })?;

    let id = details
        .get("videoId")
        .and_then(Value::as_str)
        .unwrap_or(requested_id)
        .to_string();
    let title = details
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let author = details
        .get("author")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| vec![s.to_string()])
        .unwrap_or_default();
    let channel_id = details
        .get("channelId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(|s| ArtistId(s.to_string()));
    let duration_secs = details
        .get("lengthSeconds")
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<u32>().ok());
    let thumbnails = parse_thumbnails(details.get("thumbnail"));
    let is_playable = root
        .get("playabilityStatus")
        .and_then(|p| p.get("status"))
        .and_then(Value::as_str)
        .is_some_and(|s| s.eq_ignore_ascii_case("OK"));

    Ok(TrackDetail {
        id: TrackId(id),
        title,
        artists: author,
        channel_id,
        duration_secs,
        thumbnails,
        is_playable,
    })
}

fn find_header_renderer(root: &Value) -> Option<&Value> {
    root.get("header")
        .and_then(|h| {
            h.get("musicResponsiveHeaderRenderer")
                .or_else(|| h.get("musicDetailHeaderRenderer"))
                .or_else(|| h.get("musicImmersiveHeaderRenderer"))
        })
        .or_else(|| {
            let mut found = None;
            fn search_header<'b>(v: &'b Value, dst: &mut Option<&'b Value>) {
                if dst.is_some() {
                    return;
                }
                match v {
                    Value::Object(m) => {
                        if let Some(h) = m
                            .get("musicResponsiveHeaderRenderer")
                            .or_else(|| m.get("musicDetailHeaderRenderer"))
                            .or_else(|| m.get("musicImmersiveHeaderRenderer"))
                        {
                            *dst = Some(h);
                            return;
                        }
                        for child in m.values() {
                            search_header(child, dst);
                        }
                    }
                    Value::Array(a) => {
                        for child in a {
                            search_header(child, dst);
                        }
                    }
                    _ => {}
                }
            }
            search_header(root, &mut found);
            found
        })
}

fn parse_album_detail(album_id: &str, root: &Value) -> Result<AlbumDetail, SourceError> {
    let header = find_header_renderer(root)
        .ok_or_else(|| SourceError::Parse("missing album header renderer".to_string()))?;

    let title = collect_runs_text(header.get("title"));
    let subtitle_runs = header
        .get("subtitle")
        .and_then(|s| s.get("runs"))
        .and_then(Value::as_array);

    let mut artists = Vec::new();
    let mut year = None;
    if let Some(runs) = subtitle_runs {
        for run in runs {
            let text = run.get("text").and_then(Value::as_str).unwrap_or("").trim();
            if text.is_empty() || text == "•" || text == "," {
                continue;
            }
            if text.len() == 4 && text.chars().all(|c| c.is_ascii_digit()) {
                year = Some(text.to_string());
            } else if extract_browse_id_from_run(run).is_some() {
                artists.push(text.to_string());
            }
        }
    }
    if artists.is_empty() {
        let strap = collect_runs_text(
            header
                .get("straplineTextOne")
                .or_else(|| header.get("subtitle")),
        );
        if !strap.is_empty() {
            artists.push(strap);
        }
    }

    let thumbnails = parse_thumbnails(header.get("thumbnail"));
    let mut raw_items = Vec::new();
    walk_list_items(root, &mut raw_items);

    let mut tracks = Vec::new();
    let mut dummy_albums = Vec::new();
    let mut dummy_artists = Vec::new();
    for item in raw_items {
        classify_list_item(item, &mut tracks, &mut dummy_albums, &mut dummy_artists);
    }

    for t in &mut tracks {
        if t.artists.is_empty() && !artists.is_empty() {
            t.artists = artists.clone();
        }
        if t.thumbnails.is_empty() {
            t.thumbnails = thumbnails.clone();
        }
    }

    Ok(AlbumDetail {
        id: AlbumId(album_id.to_string()),
        title,
        artists,
        year,
        thumbnails,
        tracks,
    })
}

fn parse_artist_detail(artist_id: &str, root: &Value) -> Result<ArtistDetail, SourceError> {
    let header = find_header_renderer(root)
        .ok_or_else(|| SourceError::Parse("missing artist header renderer".to_string()))?;

    let name = collect_runs_text(header.get("title"));
    let description = Some(collect_runs_text(header.get("description"))).filter(|s| !s.is_empty());
    let thumbnails = parse_thumbnails(header.get("thumbnail"));
    let subscribers = header
        .get("subscriptionButton")
        .and_then(|b| b.get("subscribeButtonRenderer"))
        .and_then(|s| s.get("subscriberCountText"))
        .map(|v| collect_runs_text(Some(v)))
        .filter(|s| !s.is_empty());

    let mut raw_list = Vec::new();
    walk_list_items(root, &mut raw_list);
    let mut top_tracks = Vec::new();
    let mut albums = Vec::new();
    let mut dummy_artists = Vec::new();
    for item in raw_list {
        classify_list_item(item, &mut top_tracks, &mut albums, &mut dummy_artists);
    }

    let mut two_row = Vec::new();
    walk_two_row_items(root, &mut two_row);
    for card in two_row {
        let card_title = collect_runs_text(card.get("title"));
        let browse_id = card
            .get("navigationEndpoint")
            .and_then(|n| n.get("browseEndpoint"))
            .and_then(|b| b.get("browseId"))
            .and_then(Value::as_str);
        if let Some(id) = browse_id {
            if id.starts_with("MPREb_") && !card_title.is_empty() {
                let year = Some(collect_runs_text(card.get("subtitle"))).filter(|s| !s.is_empty());
                let thumbs = parse_thumbnails(card.get("thumbnailRenderer"));
                albums.push(AlbumSummary {
                    id: AlbumId(id.to_string()),
                    title: card_title,
                    artists: vec![name.clone()],
                    year,
                    thumbnails: thumbs,
                });
            }
        }
    }

    Ok(ArtistDetail {
        id: ArtistId(artist_id.to_string()),
        name,
        description,
        subscribers,
        thumbnails,
        top_tracks,
        albums,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::{HttpBytesResponse, HttpResponse};
    use std::collections::VecDeque;
    use std::fs;
    use std::sync::Mutex;

    struct CapturedRequest {
        url: String,
        headers: Vec<(String, String)>,
    }

    struct MockTransport {
        posts: Mutex<VecDeque<HttpResponse>>,
        gets: Mutex<VecDeque<HttpBytesResponse>>,
        captured: Mutex<Vec<CapturedRequest>>,
    }

    impl MockTransport {
        fn with_posts(posts: Vec<HttpResponse>) -> Self {
            Self {
                posts: Mutex::new(posts.into()),
                gets: Mutex::new(VecDeque::new()),
                captured: Mutex::new(Vec::new()),
            }
        }

        fn captured(&self) -> Vec<CapturedRequest> {
            let guard = self.captured.lock().expect("lock");
            guard
                .iter()
                .map(|r| CapturedRequest {
                    url: r.url.clone(),
                    headers: r.headers.clone(),
                })
                .collect()
        }
    }

    impl HttpTransport for MockTransport {
        fn post_json(
            &self,
            url: &str,
            headers: &[(&str, &str)],
            _body: &str,
        ) -> Result<HttpResponse, SourceError> {
            self.captured.lock().expect("lock").push(CapturedRequest {
                url: url.to_string(),
                headers: headers
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
            });
            self.posts
                .lock()
                .expect("lock")
                .pop_front()
                .ok_or_else(|| SourceError::Http("no mock POST response left".to_string()))
        }

        fn get_bytes(
            &self,
            _url: &str,
            _headers: &[(&str, &str)],
        ) -> Result<HttpBytesResponse, SourceError> {
            self.gets
                .lock()
                .expect("lock")
                .pop_front()
                .ok_or_else(|| SourceError::Http("no mock GET response left".to_string()))
        }
    }

    fn temp_cache_dir(name: &str) -> PathBuf {
        let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("test-tmp")
            .join(name);
        let _ = fs::remove_dir_all(&p);
        p
    }

    #[test]
    fn parses_duration_strings() {
        assert_eq!(parse_duration_secs("4:14"), Some(254));
        assert_eq!(parse_duration_secs("1:02:05"), Some(3725));
        assert_eq!(parse_duration_secs("Song"), None);
    }

    #[test]
    fn searches_parses_results_and_serves_repeat_query_from_disk_cache() {
        let search_json = r#"{
          "contents": {
            "tabbedSearchResultsRenderer": {
              "tabs": [{
                "tabRenderer": {
                  "content": {
                    "sectionListRenderer": {
                      "contents": [{
                        "musicShelfRenderer": {
                          "contents": [
                            {
                              "musicResponsiveListItemRenderer": {
                                "playlistItemData": { "videoId": "HOxWN893k9k" },
                                "thumbnail": {
                                  "musicThumbnailRenderer": {
                                    "thumbnail": {
                                      "thumbnails": [{ "url": "https://img.example/120.jpg", "width": 120, "height": 120 }]
                                    }
                                  }
                                },
                                "flexColumns": [
                                  {
                                    "musicResponsiveListItemFlexColumnRenderer": {
                                      "text": { "runs": [{ "text": "Yeu Mot Nguoi Co Le" }] }
                                    }
                                  },
                                  {
                                    "musicResponsiveListItemFlexColumnRenderer": {
                                      "text": {
                                        "runs": [
                                          { "text": "Lou Hoang", "navigationEndpoint": { "browseEndpoint": { "browseId": "UC12345" } } },
                                          { "text": " • " },
                                          { "text": "Single Album", "navigationEndpoint": { "browseEndpoint": { "browseId": "MPREb_abc" } } },
                                          { "text": " • " },
                                          { "text": "4:14" }
                                        ]
                                      }
                                    }
                                  }
                                ]
                              }
                            },
                            {
                              "musicResponsiveListItemRenderer": {
                                "navigationEndpoint": { "browseEndpoint": { "browseId": "MPREb_album1" } },
                                "flexColumns": [
                                  { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Greatest Hits" }] } } },
                                  { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "2024" }] } } }
                                ]
                              }
                            },
                            {
                              "musicResponsiveListItemRenderer": {
                                "navigationEndpoint": { "browseEndpoint": { "browseId": "UC_ARTIST_1" } },
                                "flexColumns": [
                                  { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Miu Le" }] } } },
                                  { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "1.2M subscribers" }] } } }
                                ]
                              }
                            }
                          ]
                        }
                      }]
                    }
                  }
                }
              }]
            }
          }
        }"#;

        let cache_dir = temp_cache_dir("ytm-search-cache");
        let transport = MockTransport::with_posts(vec![HttpResponse {
            status: 200,
            body: search_json.to_string(),
        }]);
        let client = YtmClient::with_transport(transport, &cache_dir, Duration::ZERO);

        let first = client.search("Yeu Mot Nguoi Co Le").expect("first search");
        assert!(!first.from_cache);
        assert_eq!(client.network_requests(), 1);
        assert_eq!(first.tracks.len(), 1);
        assert_eq!(first.tracks[0].id.0, "HOxWN893k9k");
        assert_eq!(first.tracks[0].duration_secs, Some(254));
        assert_eq!(first.tracks[0].artists, vec!["Lou Hoang"]);
        assert_eq!(first.albums.len(), 1);
        assert_eq!(first.artists.len(), 1);

        let second = client
            .search("  yeu mot nguoi co le ")
            .expect("cached search");
        assert!(second.from_cache);
        assert_eq!(client.network_requests(), 1);
        assert_eq!(second.tracks, first.tracks);

        let _ = fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn parses_track_album_and_artist_details() {
        let player_json = r#"{
          "playabilityStatus": { "status": "OK" },
          "videoDetails": {
            "videoId": "HOxWN893k9k",
            "title": "Yeu Mot Nguoi Co Le",
            "lengthSeconds": "254",
            "channelId": "UC_LOU",
            "author": "Lou Hoang",
            "thumbnail": { "thumbnails": [{ "url": "https://img.example/544.jpg", "width": 544, "height": 544 }] }
          }
        }"#;
        let album_json = r#"{
          "header": {
            "musicResponsiveHeaderRenderer": {
              "title": { "runs": [{ "text": "Sample Album" }] },
              "subtitle": { "runs": [
                { "text": "Lou Hoang", "navigationEndpoint": { "browseEndpoint": { "browseId": "UC_LOU" } } },
                { "text": " • " },
                { "text": "2020" }
              ] },
              "thumbnail": { "musicThumbnailRenderer": { "thumbnail": { "thumbnails": [{ "url": "https://img.example/alb.jpg", "width": 226, "height": 226 }] } } }
            }
          },
          "contents": {
            "items": [{
              "musicResponsiveListItemRenderer": {
                "playlistItemData": { "videoId": "TRACK_A" },
                "flexColumns": [
                  { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Track A" }] } } },
                  { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "3:10" }] } } }
                ]
              }
            }]
          }
        }"#;
        let artist_json = r#"{
          "header": {
            "musicImmersiveHeaderRenderer": {
              "title": { "runs": [{ "text": "Lou Hoang" }] },
              "description": { "runs": [{ "text": "Vietnamese singer" }] },
              "subscriptionButton": { "subscribeButtonRenderer": { "subscriberCountText": { "runs": [{ "text": "500K subscribers" }] } } }
            }
          },
          "contents": {
            "cards": [{
              "musicTwoRowItemRenderer": {
                "title": { "runs": [{ "text": "Debut EP" }] },
                "subtitle": { "runs": [{ "text": "2019" }] },
                "navigationEndpoint": { "browseEndpoint": { "browseId": "MPREb_debut" } }
              }
            }]
          }
        }"#;

        let cache_dir = temp_cache_dir("ytm-details-cache");
        let transport = MockTransport::with_posts(vec![
            HttpResponse {
                status: 200,
                body: player_json.to_string(),
            },
            HttpResponse {
                status: 200,
                body: album_json.to_string(),
            },
            HttpResponse {
                status: 200,
                body: artist_json.to_string(),
            },
        ]);
        let client = YtmClient::with_transport(transport, &cache_dir, Duration::ZERO);

        let track = client
            .get_track(&TrackId("HOxWN893k9k".to_string()))
            .expect("track");
        assert!(track.is_playable);
        assert_eq!(track.duration_secs, Some(254));

        let album = client
            .get_album(&AlbumId("MPREb_test".to_string()))
            .expect("album");
        assert_eq!(album.title, "Sample Album");
        assert_eq!(album.year.as_deref(), Some("2020"));
        assert_eq!(album.tracks.len(), 1);
        assert_eq!(album.tracks[0].artists, vec!["Lou Hoang"]);

        let artist = client
            .get_artist(&ArtistId("UC_LOU".to_string()))
            .expect("artist");
        assert_eq!(artist.name, "Lou Hoang");
        assert_eq!(artist.subscribers.as_deref(), Some("500K subscribers"));
        assert_eq!(artist.albums.len(), 1);
        assert_eq!(artist.albums[0].id.0, "MPREb_debut");

        let _ = fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn requires_auth_for_personal_endpoints_and_injects_sapisidhash() {
        let cache_dir = temp_cache_dir("ytm-auth-endpoints");
        let home_json = r#"{
          "contents": {
            "musicCarouselShelfRenderer": {
              "header": { "musicCarouselShelfBasicHeaderRenderer": { "title": { "runs": [{ "text": "Quick picks" }] } } },
              "contents": [{
                "musicTwoRowItemRenderer": {
                  "title": { "runs": [{ "text": "Song One" }] },
                  "subtitle": { "runs": [{ "text": "Artist One" }] },
                  "navigationEndpoint": { "watchEndpoint": { "videoId": "VID_1" } }
                }
              }]
            }
          }
        }"#;
        let playlists_json = r#"{
          "contents": [{
            "musicTwoRowItemRenderer": {
              "title": { "runs": [{ "text": "My Favorites" }] },
              "subtitle": { "runs": [{ "text": "12 songs" }] },
              "navigationEndpoint": { "browseEndpoint": { "browseId": "VLPL_123" } }
            }
          }]
        }"#;
        let liked_json = r#"{
          "header": { "musicResponsiveHeaderRenderer": { "title": { "runs": [{ "text": "Liked Music" }] } } },
          "contents": [{
            "musicResponsiveListItemRenderer": {
              "playlistItemData": { "videoId": "LIKED_1" },
              "flexColumns": [
                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Liked Track" }] } } },
                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "3:00" }] } } }
              ]
            }
          }]
        }"#;
        let history_json = r#"{
          "contents": [{
            "musicResponsiveListItemRenderer": {
              "playlistItemData": { "videoId": "HIST_1" },
              "flexColumns": [
                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "History Track" }] } } },
                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "2:45" }] } } }
              ]
            }
          }]
        }"#;
        let radio_json = r#"{
          "contents": {
            "playlistPanelRenderer": {
              "contents": [{
                "playlistPanelVideoRenderer": {
                  "videoId": "RADIO_1",
                  "title": { "runs": [{ "text": "Radio Next" }] },
                  "longBylineText": { "runs": [{ "text": "Radio Artist", "navigationEndpoint": { "browseEndpoint": { "browseId": "UC_R" } } }] },
                  "lengthText": { "runs": [{ "text": "4:00" }] }
                }
              }]
            }
          }
        }"#;
        let like_ack = r#"{ "responseContext": {} }"#;

        let transport = MockTransport::with_posts(vec![
            HttpResponse {
                status: 200,
                body: home_json.to_string(),
            },
            HttpResponse {
                status: 200,
                body: playlists_json.to_string(),
            },
            HttpResponse {
                status: 200,
                body: liked_json.to_string(),
            },
            HttpResponse {
                status: 200,
                body: history_json.to_string(),
            },
            HttpResponse {
                status: 200,
                body: radio_json.to_string(),
            },
            HttpResponse {
                status: 200,
                body: like_ack.to_string(),
            },
        ]);
        let client = YtmClient::with_transport(transport, &cache_dir, Duration::ZERO);

        assert!(matches!(
            client.get_library_playlists(),
            Err(SourceError::AuthRequired)
        ));
        assert!(matches!(
            client.get_liked_songs(),
            Err(SourceError::AuthRequired)
        ));
        assert!(matches!(
            client.get_history(),
            Err(SourceError::AuthRequired)
        ));
        assert!(matches!(
            client.set_like_status(&TrackId("V1".to_string()), LikeStatus::Liked),
            Err(SourceError::AuthRequired)
        ));

        let netscape = ".youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tSAPI_VAL\n.youtube.com\tTRUE\t/\tTRUE\t0\tLOGIN_INFO\tLOGIN_VAL\n";
        client.set_auth_cookies(AuthCookies::from_netscape_text(netscape));

        let home = client.get_home().expect("home");
        assert_eq!(home.sections.len(), 1);
        assert_eq!(home.sections[0].tracks[0].id.0, "VID_1");

        let playlists = client.get_library_playlists().expect("playlists");
        assert_eq!(playlists.len(), 1);
        assert_eq!(playlists[0].id.0, "VLPL_123");

        let liked = client.get_liked_songs().expect("liked");
        assert_eq!(liked.tracks.len(), 1);
        assert_eq!(liked.tracks[0].id.0, "LIKED_1");

        let hist = client.get_history().expect("history");
        assert_eq!(hist.len(), 1);
        assert_eq!(hist[0].id.0, "HIST_1");

        let radio = client
            .get_radio_queue(&TrackId("HIST_1".to_string()))
            .expect("radio");
        assert_eq!(radio.len(), 1);
        assert_eq!(radio[0].id.0, "RADIO_1");
        assert_eq!(radio[0].duration_secs, Some(240));

        client
            .set_like_status(&TrackId("RADIO_1".to_string()), LikeStatus::Liked)
            .expect("like");

        let captured = client.transport.captured();
        assert_eq!(captured.len(), 6);
        assert!(captured[1]
            .headers
            .iter()
            .any(|(k, v)| k == "Authorization" && v.starts_with("SAPISIDHASH ")));
        assert!(captured[1]
            .headers
            .iter()
            .any(|(k, v)| k == "Cookie" && v.contains("SAPISID=SAPI_VAL")));
        assert!(captured[5].url.contains("/like/like"));

        let _ = fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn stops_immediately_on_http_429_rate_limit() {
        let cache_dir = temp_cache_dir("ytm-429-cache");
        let transport = MockTransport::with_posts(vec![HttpResponse {
            status: 429,
            body: "Too Many Requests".to_string(),
        }]);
        let client = YtmClient::with_transport(transport, &cache_dir, Duration::ZERO);

        let err = client.search("test").expect_err("expected 429 error");
        assert!(matches!(err, SourceError::RateLimited));
        let _ = fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn fetches_and_caches_plain_lyrics_from_innertube_next_and_browse() {
        let cache_dir = temp_cache_dir("ytm-lyrics-cache");
        let next_body = json!({
            "contents": {
                "singleColumnMusicWatchNextResultsRenderer": {
                    "tabbedRenderer": {
                        "watchNextTabbedResultsRenderer": {
                            "tabs": [
                                {
                                    "tabRenderer": {
                                        "title": "Lyrics",
                                        "endpoint": {
                                            "browseEndpoint": { "browseId": "MPLYt_ABC123" }
                                        }
                                    }
                                }
                            ]
                        }
                    }
                }
            }
        })
        .to_string();
        let browse_body = json!({
            "contents": {
                "sectionListRenderer": {
                    "contents": [
                        {
                            "musicDescriptionShelfRenderer": {
                                "description": {
                                    "runs": [
                                        { "text": "First plain line\n" },
                                        { "text": "Second plain line" }
                                    ]
                                }
                            }
                        }
                    ]
                }
            }
        })
        .to_string();

        let transport = MockTransport::with_posts(vec![
            HttpResponse {
                status: 200,
                body: next_body,
            },
            HttpResponse {
                status: 200,
                body: browse_body,
            },
        ]);
        let client = YtmClient::with_transport(transport, &cache_dir, Duration::ZERO);

        let id = TrackId("VID_LYR_1".to_string());
        let first = client
            .get_track_lyrics(&id)
            .expect("first lyrics call")
            .expect("lyrics found");
        assert_eq!(first, "First plain line\nSecond plain line");
        assert_eq!(client.network_requests(), 2);

        let second = client
            .get_track_lyrics(&id)
            .expect("cached lyrics call")
            .expect("cached lyrics found");
        assert_eq!(second, first);
        assert_eq!(client.network_requests(), 2);

        let _ = fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn parses_counterpart_renderer_atv_to_omv_and_omv_to_atv() {
        let atv_next = json!({
            "contents": {
                "singleColumnMusicWatchNextResultsRenderer": {
                    "tabbedRenderer": {
                        "watchNextTabbedResultsRenderer": {
                            "tabs": [{
                                "tabRenderer": {
                                    "content": {
                                        "musicQueueRenderer": {
                                            "content": {
                                                "playlistPanelRenderer": {
                                                    "contents": [{
                                                        "playlistPanelVideoWrapperRenderer": {
                                                            "primaryRenderer": {
                                                                "playlistPanelVideoRenderer": {
                                                                    "videoId": "J7p4bzqLvCw",
                                                                    "navigationEndpoint": {
                                                                        "watchEndpoint": {
                                                                            "watchEndpointMusicSupportedConfigs": {
                                                                                "watchEndpointMusicConfig": {
                                                                                    "musicVideoType": "MUSIC_VIDEO_TYPE_ATV"
                                                                                }
                                                                            }
                                                                        }
                                                                    }
                                                                }
                                                            },
                                                            "counterpart": [{
                                                                "counterpartRenderer": {
                                                                    "playlistPanelVideoRenderer": {
                                                                        "videoId": "4NRXx6U8ABQ",
                                                                        "navigationEndpoint": {
                                                                            "watchEndpoint": {
                                                                                "watchEndpointMusicSupportedConfigs": {
                                                                                    "watchEndpointMusicConfig": {
                                                                                        "musicVideoType": "MUSIC_VIDEO_TYPE_OMV"
                                                                                    }
                                                                                }
                                                                            }
                                                                        }
                                                                    }
                                                                }
                                                            }]
                                                        }
                                                    }]
                                                }
                                            }
                                        }
                                    }
                                }
                            }]
                        }
                    }
                }
            }
        });

        let from_atv =
            parse_counterpart_from_next("J7p4bzqLvCw", &atv_next).expect("ATV -> OMV counterpart");
        assert_eq!(from_atv.audio_id.as_deref(), Some("J7p4bzqLvCw"));
        assert_eq!(from_atv.video_id.as_deref(), Some("4NRXx6U8ABQ"));
        assert_eq!(from_atv.via, "counterpart_renderer");

        let from_omv =
            parse_counterpart_from_next("4NRXx6U8ABQ", &atv_next).expect("OMV -> ATV counterpart");
        assert_eq!(from_omv.audio_id.as_deref(), Some("J7p4bzqLvCw"));
        assert_eq!(from_omv.video_id.as_deref(), Some("4NRXx6U8ABQ"));
    }

    #[test]
    fn picks_official_music_video_over_lyrics_audio_and_live() {
        let mk = |id: &str, title: &str, artist: &str, dur: u32| TrackSummary {
            id: TrackId(id.to_string()),
            title: title.to_string(),
            artists: vec![artist.to_string()],
            artist_refs: Vec::new(),
            album: None,
            duration_secs: Some(dur),
            thumbnails: Vec::new(),
        };
        let candidates = vec![
            mk("LYRICS_0001", "Blinding Lights (Lyrics)", "The Weeknd", 200),
            mk(
                "AUDIO_00002",
                "Blinding Lights (Official Audio)",
                "The Weeknd",
                202,
            ),
            mk(
                "LIVE_000003",
                "Blinding Lights (Live at Super Bowl)",
                "The Weeknd",
                210,
            ),
            mk(
                "4NRXx6U8ABQ",
                "Blinding Lights (Official Video)",
                "The Weeknd",
                263,
            ),
        ];

        let picked = pick_best_music_video_candidate(
            "J7p4bzqLvCw",
            "Blinding Lights",
            Some("The Weeknd"),
            Some(200),
            &candidates,
        );
        assert_eq!(picked.as_deref(), Some("4NRXx6U8ABQ"));
    }

    #[test]
    fn resolves_counterpart_via_next_and_falls_back_to_video_search_with_cache() {
        let cache_dir = temp_cache_dir("ytm-counterpart-cache");
        let empty_next = json!({ "contents": {} }).to_string();
        let video_search = json!({
            "contents": {
                "tabbedSearchResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "musicShelfRenderer": {
                                            "title": { "runs": [{ "text": "Videos" }] },
                                            "contents": [{
                                                "musicResponsiveListItemRenderer": {
                                                    "playlistItemData": { "videoId": "4NRXx6U8ABQ" },
                                                    "flexColumns": [
                                                        {
                                                            "musicResponsiveListItemFlexColumnRenderer": {
                                                                "text": { "runs": [{ "text": "Blinding Lights (Official Music Video)" }] }
                                                            }
                                                        },
                                                        {
                                                            "musicResponsiveListItemFlexColumnRenderer": {
                                                                "text": { "runs": [
                                                                    { "text": "The Weeknd" },
                                                                    { "text": " • " },
                                                                    { "text": "4:23" }
                                                                ]}
                                                            }
                                                        }
                                                    ]
                                                }
                                            }]
                                        }
                                    }]
                                }
                            }
                        }
                    }]
                }
            }
        })
        .to_string();

        let transport = MockTransport::with_posts(vec![
            HttpResponse {
                status: 200,
                body: empty_next,
            },
            HttpResponse {
                status: 200,
                body: video_search,
            },
        ]);
        let client = YtmClient::with_transport(transport, &cache_dir, Duration::ZERO);

        let first = client
            .resolve_counterpart(
                &TrackId("J7p4bzqLvCw".to_string()),
                Some("Blinding Lights"),
                Some("The Weeknd"),
                Some(200),
            )
            .expect("first counterpart lookup")
            .expect("found OMV via video search");
        assert_eq!(first.video_id.as_deref(), Some("4NRXx6U8ABQ"));
        assert_eq!(first.audio_id.as_deref(), Some("J7p4bzqLvCw"));
        assert_eq!(first.via, "video_search");
        assert_eq!(client.network_requests(), 2);

        let second = client
            .resolve_counterpart(
                &TrackId("J7p4bzqLvCw".to_string()),
                Some("Blinding Lights"),
                Some("The Weeknd"),
                Some(200),
            )
            .expect("cached counterpart lookup")
            .expect("cached OMV");
        assert_eq!(second, first);
        assert_eq!(client.network_requests(), 2);

        let _ = fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn inherits_artist_from_music_card_shelf_for_top_result_songs() {
        let search_body = json!({
            "contents": {
                "tabbedSearchResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "musicCardShelfRenderer": {
                                            "title": {
                                                "runs": [{
                                                    "text": "Sơn Tùng M-TP",
                                                    "navigationEndpoint": {
                                                        "browseEndpoint": { "browseId": "UC3muIvzjhubNpJ4Pn_0kCQw" }
                                                    }
                                                }]
                                            },
                                            "subtitle": {
                                                "runs": [{ "text": "Artist • 1.2M monthly audience" }]
                                            },
                                            "contents": [{
                                                "musicResponsiveListItemRenderer": {
                                                    "playlistItemData": { "videoId": "TOP_SONG_11" },
                                                    "flexColumns": [
                                                        {
                                                            "musicResponsiveListItemFlexColumnRenderer": {
                                                                "text": { "runs": [{ "text": "SUPERCAR" }] }
                                                            }
                                                        },
                                                        {
                                                            "musicResponsiveListItemFlexColumnRenderer": {
                                                                "text": { "runs": [
                                                                    { "text": "Song" },
                                                                    { "text": " • " },
                                                                    { "text": "2:35" }
                                                                ]}
                                                            }
                                                        },
                                                        {
                                                            "musicResponsiveListItemFlexColumnRenderer": {
                                                                "text": { "runs": [{ "text": "7.8M plays" }] }
                                                            }
                                                        }
                                                    ]
                                                }
                                            }]
                                        }
                                    }]
                                }
                            }
                        }
                    }]
                }
            }
        });

        let parsed = parse_search_results(&search_body);
        assert_eq!(parsed.tracks.len(), 1);
        assert_eq!(parsed.tracks[0].title, "SUPERCAR");
        assert_eq!(parsed.tracks[0].artists, vec!["Sơn Tùng M-TP"]);
        assert_eq!(
            parsed.tracks[0].artist_refs[0]
                .id
                .as_ref()
                .map(|i| i.0.as_str()),
            Some("UC3muIvzjhubNpJ4Pn_0kCQw")
        );
    }

    #[test]
    fn parses_duration_from_flex_column_2_even_when_artist_present_and_from_accessibility() {
        let search_body = json!({
            "contents": {
                "tabbedSearchResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [
                                        {
                                            "musicShelfRenderer": {
                                                "contents": [
                                                    {
                                                        "musicResponsiveListItemRenderer": {
                                                            "playlistItemData": { "videoId": "FLEX2_DUR" },
                                                            "flexColumns": [
                                                                {
                                                                    "musicResponsiveListItemFlexColumnRenderer": {
                                                                        "text": { "runs": [{ "text": "Nơi Này Có Anh" }] }
                                                                    }
                                                                },
                                                                {
                                                                    "musicResponsiveListItemFlexColumnRenderer": {
                                                                        "text": {
                                                                            "runs": [{
                                                                                "text": "Sơn Tùng M-TP",
                                                                                "navigationEndpoint": {
                                                                                    "browseEndpoint": { "browseId": "UC3muIvzjhubNpJ4Pn_0kCQw" }
                                                                                }
                                                                            }]
                                                                        }
                                                                    }
                                                                },
                                                                {
                                                                    "musicResponsiveListItemFlexColumnRenderer": {
                                                                        "text": { "runs": [{ "text": "m-tp M-TP" }, { "text": " • " }, { "text": "4:21" }] }
                                                                    }
                                                                }
                                                            ]
                                                        }
                                                    },
                                                    {
                                                        "musicResponsiveListItemRenderer": {
                                                            "playlistItemData": { "videoId": "A11Y_DUR" },
                                                            "flexColumns": [
                                                                {
                                                                    "musicResponsiveListItemFlexColumnRenderer": {
                                                                        "text": { "runs": [{ "text": "Hãy Trao Cho Anh" }] }
                                                                    }
                                                                },
                                                                {
                                                                    "musicResponsiveListItemFlexColumnRenderer": {
                                                                        "text": {
                                                                            "runs": [{ "text": "Sơn Tùng M-TP Official" }]
                                                                        }
                                                                    }
                                                                }
                                                            ],
                                                            "accessibility": {
                                                                "accessibilityData": {
                                                                    "label": "Hãy Trao Cho Anh, Sơn Tùng M-TP Official, 4 phút, 6 giây"
                                                                }
                                                            }
                                                        }
                                                    }
                                                ]
                                            }
                                        }
                                    ]
                                }
                            }
                        }
                    }]
                }
            }
        });

        let parsed = parse_search_results(&search_body);
        assert_eq!(parsed.tracks.len(), 2);
        assert_eq!(parsed.tracks[0].duration_secs, Some(261));
        assert_eq!(parsed.tracks[0].artists, vec!["Sơn Tùng M-TP"]);
        assert_eq!(parsed.tracks[1].duration_secs, Some(246));
        assert_eq!(parsed.tracks[1].artists, vec!["Sơn Tùng M-TP Official"]);
    }

    #[test]
    fn parses_spoken_duration_english_and_vietnamese() {
        assert_eq!(
            parse_spoken_duration_secs("3 minutes, 45 seconds"),
            Some(225)
        );
        assert_eq!(
            parse_spoken_duration_secs("1 hour, 2 minutes, 5 seconds"),
            Some(3725)
        );
        assert_eq!(parse_spoken_duration_secs("4 phút 21 giây"), Some(261));
        assert_eq!(parse_spoken_duration_secs("Live • 3:45 • Audio"), Some(225));
        assert_eq!(parse_spoken_duration_secs("Sơn Tùng M-TP Official"), None);
    }

    #[test]
    fn enriches_unfiltered_search_with_songs_filter_for_durations_and_albums() {
        let unfiltered_body = json!({
            "contents": {
                "tabbedSearchResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "musicShelfRenderer": {
                                            "title": { "runs": [{ "text": "Songs" }] },
                                            "contents": [
                                                {
                                                    "musicResponsiveListItemRenderer": {
                                                        "playlistItemData": { "videoId": "TOP_OK" },
                                                        "flexColumns": [
                                                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "SUPERCAR" }] } } },
                                                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Sơn Tùng M-TP" }, { "text": " • " }, { "text": "2:35" }] } } }
                                                        ]
                                                    }
                                                },
                                                {
                                                    "musicResponsiveListItemRenderer": {
                                                        "playlistItemData": { "videoId": "NO_DUR_1" },
                                                        "flexColumns": [
                                                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Cơn Mưa Xa Dần" }] } } },
                                                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Song" }, { "text": " • " }, { "text": "Sơn Tùng M-TP" }] } } }
                                                        ]
                                                    }
                                                }
                                            ]
                                        }
                                    }]
                                }
                            }
                        }
                    }]
                }
            }
        });

        let songs_body = json!({
            "contents": {
                "tabbedSearchResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "musicShelfRenderer": {
                                            "title": { "runs": [{ "text": "Songs" }] },
                                            "contents": [
                                                {
                                                    "musicResponsiveListItemRenderer": {
                                                        "playlistItemData": { "videoId": "NO_DUR_1" },
                                                        "flexColumns": [
                                                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Cơn Mưa Xa Dần" }] } } },
                                                            {
                                                                "musicResponsiveListItemFlexColumnRenderer": {
                                                                    "text": {
                                                                        "runs": [
                                                                            { "text": "Sơn Tùng M-TP" },
                                                                            { "text": " • " },
                                                                            { "text": "3:51" }
                                                                        ]
                                                                    }
                                                                }
                                                            }
                                                        ]
                                                    }
                                                },
                                                {
                                                    "musicResponsiveListItemRenderer": {
                                                        "playlistItemData": { "videoId": "SONG_2" },
                                                        "flexColumns": [
                                                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Nơi Này Có Anh" }] } } },
                                                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Sơn Tùng M-TP" }, { "text": " • " }, { "text": "4:21" }] } } }
                                                        ]
                                                    }
                                                }
                                            ]
                                        }
                                    }]
                                }
                            }
                        }
                    }]
                }
            }
        });

        let cache_dir =
            std::env::temp_dir().join(format!("yourust_search_enrich_{}", std::process::id()));
        let _ = fs::remove_dir_all(&cache_dir);
        let transport = MockTransport::with_posts(vec![
            HttpResponse {
                status: 200,
                body: unfiltered_body.to_string(),
            },
            HttpResponse {
                status: 200,
                body: songs_body.to_string(),
            },
        ]);
        let client = YtmClient::with_transport(transport, &cache_dir, Duration::ZERO);

        let res = client.search("Son Tung MTP").expect("enriched search");
        assert!(!res.from_cache);
        assert_eq!(client.network_requests(), 2);
        assert_eq!(res.tracks.len(), 3);
        assert_eq!(res.tracks[0].duration_secs, Some(155));
        assert_eq!(res.tracks[1].id.0, "NO_DUR_1");
        assert_eq!(res.tracks[1].duration_secs, Some(231));
        assert_eq!(res.tracks[2].id.0, "SONG_2");
        assert_eq!(res.tracks[2].duration_secs, Some(261));

        let cached = client.search("Son Tung MTP").expect("cached enriched");
        assert!(cached.from_cache);
        assert_eq!(client.network_requests(), 2);

        let _ = fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn radio_queue_skips_wrapper_counterpart_dedups_and_falls_back_to_rd_mix() {
        let rdamvm_only_seed = json!({
            "contents": {
                "singleColumnMusicWatchNextResultsRenderer": {
                    "tabbedRenderer": {
                        "watchNextTabbedResultsRenderer": {
                            "tabs": [{
                                "tabRenderer": {
                                    "content": {
                                        "musicQueueRenderer": {
                                            "content": {
                                                "playlistPanelRenderer": {
                                                    "contents": [{
                                                        "playlistPanelVideoRenderer": {
                                                            "videoId": "SEED_1",
                                                            "title": { "runs": [{ "text": "Seed Song" }] },
                                                            "longBylineText": { "runs": [{ "text": "Artist A" }] },
                                                            "lengthText": { "runs": [{ "text": "3:20" }] }
                                                        }
                                                    }]
                                                }
                                            }
                                        }
                                    }
                                }
                            }]
                        }
                    }
                }
            }
        });

        let rd_mix_body = json!({
            "contents": {
                "singleColumnMusicWatchNextResultsRenderer": {
                    "tabbedRenderer": {
                        "watchNextTabbedResultsRenderer": {
                            "tabs": [{
                                "tabRenderer": {
                                    "content": {
                                        "musicQueueRenderer": {
                                            "content": {
                                                "playlistPanelRenderer": {
                                                    "contents": [
                                                        {
                                                            "playlistPanelVideoWrapperRenderer": {
                                                                "primaryRenderer": {
                                                                    "playlistPanelVideoRenderer": {
                                                                        "videoId": "REC_1",
                                                                        "title": { "runs": [{ "text": "Recommended One" }] },
                                                                        "longBylineText": { "runs": [{ "text": "Artist B" }] },
                                                                        "lengthText": { "runs": [{ "text": "3:45" }] }
                                                                    }
                                                                },
                                                                "counterpart": [{
                                                                    "counterpartRenderer": {
                                                                        "playlistPanelVideoRenderer": {
                                                                            "videoId": "COUNTERPART_MV",
                                                                            "title": { "runs": [{ "text": "Recommended One MV" }] },
                                                                            "longBylineText": { "runs": [{ "text": "Artist B" }] },
                                                                            "lengthText": { "runs": [{ "text": "4:00" }] }
                                                                        }
                                                                    }
                                                                }]
                                                            }
                                                        },
                                                        {
                                                            "playlistPanelVideoRenderer": {
                                                                "videoId": "REC_1",
                                                                "title": { "runs": [{ "text": "Duplicate Recommended One" }] },
                                                                "longBylineText": { "runs": [{ "text": "Artist B" }] },
                                                                "lengthText": { "runs": [{ "text": "3:45" }] }
                                                            }
                                                        },
                                                        {
                                                            "playlistPanelVideoRenderer": {
                                                                "videoId": "REC_2",
                                                                "title": { "runs": [{ "text": "Recommended Two" }] },
                                                                "longBylineText": { "runs": [{ "text": "Artist C" }] },
                                                                "lengthText": { "runs": [{ "text": "4:10" }] }
                                                            }
                                                        }
                                                    ]
                                                }
                                            }
                                        }
                                    }
                                }
                            }]
                        }
                    }
                }
            }
        });

        let cache_dir =
            std::env::temp_dir().join(format!("yourust_radio_fallback_{}", std::process::id()));
        let _ = fs::remove_dir_all(&cache_dir);
        let transport = MockTransport::with_posts(vec![
            HttpResponse {
                status: 200,
                body: rdamvm_only_seed.to_string(),
            },
            HttpResponse {
                status: 200,
                body: rd_mix_body.to_string(),
            },
        ]);
        let client = YtmClient::with_transport(transport, &cache_dir, Duration::ZERO);

        let tracks = client
            .get_radio_queue(&TrackId("SEED_1".to_string()))
            .expect("radio fallback");
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].id.0, "REC_1");
        assert_eq!(tracks[1].id.0, "REC_2");

        let captured = client.transport.captured();
        assert_eq!(captured.len(), 2);
        assert!(captured[0].url.contains("/youtubei/v1/next"));
        assert!(captured[1].url.contains("/youtubei/v1/next"));

        let _ = fs::remove_dir_all(&cache_dir);
    }
}
