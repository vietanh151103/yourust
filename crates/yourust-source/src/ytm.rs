//! Unofficial YouTube Music InnerTube (`WEB_REMIX`) client implementing [`MusicSource`].

use crate::auth::AuthCookies;
use crate::cache::DiskCache;
use crate::http::HttpTransport;
use crate::model::{
    AlbumDetail, AlbumId, AlbumRef, AlbumSummary, ArtistDetail, ArtistId, ArtistRef, ArtistSummary,
    HomeFeed, HomeSection, LikeStatus, PlaylistDetail, PlaylistId, PlaylistSummary, SearchResults,
    Thumbnail, TrackDetail, TrackId, TrackSummary,
};
use crate::rate_limit::RateLimiter;
use crate::{MusicSource, SourceError};
use log::{debug, warn};
use serde_json::{json, Value};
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

/// YouTube Music client backed by a pluggable [`HttpTransport`], disk cache, and rate limiter.
pub struct YtmClient<T: HttpTransport> {
    transport: T,
    cache: DiskCache,
    limiter: RateLimiter,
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
        self.limiter.request_count()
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
        self.limiter.acquire();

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
        let cache_key = format!("{}:{}", self.auth_scope(), trimmed.to_ascii_lowercase());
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
            "isAudioOnly": true,
        });
        let root = self.post_innertube(NEXT_URL, &payload)?;
        let tracks = parse_radio_tracks(&root);
        if let Err(err) = self
            .cache
            .put_json("radio", &cache_key, RADIO_CACHE_TTL, &tracks)
        {
            warn!("failed to cache radio queue: {err}");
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

        self.limiter.acquire();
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

fn parse_list_item_metadata(
    item: &Value,
) -> (Vec<String>, Vec<ArtistRef>, Option<AlbumRef>, Option<u32>) {
    let mut artists = Vec::new();
    let mut artist_refs = Vec::new();
    let mut album = None;
    let mut duration_secs = None;

    if let Some(runs) = parse_flex_column_runs(item, 1) {
        for run in runs {
            let text = run.get("text").and_then(Value::as_str).unwrap_or("").trim();
            if text.is_empty() || text == "•" || text == "," || text == "&" {
                continue;
            }
            if let Some(secs) = parse_duration_secs(text) {
                duration_secs = Some(secs);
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
            } else if !matches!(
                text,
                "Song" | "Video" | "Single" | "EP" | "Album" | "Artist"
            ) && artists.is_empty()
                && !text.ends_with("plays")
                && !text.ends_with("views")
            {
                artists.push(text.to_string());
                artist_refs.push(ArtistRef {
                    id: None,
                    name: text.to_string(),
                });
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

    (artists, artist_refs, album, duration_secs)
}

fn classify_list_item(
    item: &Value,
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
        let (artist_names, artist_refs, album, duration_secs) = parse_list_item_metadata(item);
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
        let (artist_names, _, _, _) = parse_list_item_metadata(item);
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
    } else if browse_id.starts_with("UC") {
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
        tracks.push(TrackSummary {
            id: TrackId(video_id.to_string()),
            title,
            artists,
            artist_refs: Vec::new(),
            album: None,
            duration_secs: None,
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
            if let Some(item) = map.get("playlistPanelVideoRenderer") {
                out.push(item);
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
    for item in raw_panels {
        let Some(video_id) = item.get("videoId").and_then(Value::as_str).or_else(|| {
            item.get("navigationEndpoint")
                .and_then(|n| n.get("watchEndpoint"))
                .and_then(|w| w.get("videoId"))
                .and_then(Value::as_str)
        }) else {
            continue;
        };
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
    walk_list_items(root, &mut raw_items);

    let mut results = SearchResults::default();
    for item in raw_items {
        classify_list_item(
            item,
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
}
