//! Unofficial YouTube Music InnerTube (`WEB_REMIX`) client implementing [`MusicSource`].

use crate::auth::AuthCookies;
use crate::cache::DiskCache;
use crate::http::HttpTransport;
use crate::model::{
    AccountChannel, AccountInfo, AlbumDetail, AlbumId, AlbumRef, AlbumSummary, ArtistDetail,
    ArtistDetailExtras, ArtistId, ArtistRef, ArtistReleaseBrowse, ArtistReleasesPage,
    ArtistSummary, FeedChip, HomeFeed, HomeSection, LikeStatus, MoodGroup, MoodItem, MoodPage,
    PlaylistDetail, PlaylistId, PlaylistPage, PlaylistSummary, SearchPage, SearchResults,
    SearchScope, SearchSuggestionTerm, SearchSuggestions, Thumbnail, TrackCounterpart, TrackCredit,
    TrackDetail, TrackId, TrackRating, TrackSummary,
};
use crate::rate_limit::RateLimiter;
use crate::{MusicSource, SourceError};
use log::{debug, warn};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

type CookieRotateHook = Arc<dyn Fn(&[String]) + Send + Sync>;
type AuthRefresher = Arc<dyn Fn(&str) -> Option<AuthCookies> + Send + Sync>;

const SEARCH_URL: &str = "https://music.youtube.com/youtubei/v1/search?prettyPrint=false";
const SUGGEST_URL: &str =
    "https://music.youtube.com/youtubei/v1/music/get_search_suggestions?prettyPrint=false";
const PLAYER_URL: &str = "https://music.youtube.com/youtubei/v1/player?prettyPrint=false";
const BROWSE_URL: &str = "https://music.youtube.com/youtubei/v1/browse?prettyPrint=false";
const NEXT_URL: &str = "https://music.youtube.com/youtubei/v1/next?prettyPrint=false";
const ACCOUNT_MENU_URL: &str =
    "https://music.youtube.com/youtubei/v1/account/account_menu?prettyPrint=false";
const ACCOUNTS_LIST_URL: &str =
    "https://music.youtube.com/youtubei/v1/account/accounts_list?prettyPrint=false";
const FEEDBACK_URL: &str = "https://music.youtube.com/youtubei/v1/feedback?prettyPrint=false";
const LIKE_URL: &str = "https://music.youtube.com/youtubei/v1/like/like?prettyPrint=false";
const DISLIKE_URL: &str = "https://music.youtube.com/youtubei/v1/like/dislike?prettyPrint=false";
const REMOVELIKE_URL: &str =
    "https://music.youtube.com/youtubei/v1/like/removelike?prettyPrint=false";
const SUBSCRIBE_URL: &str =
    "https://music.youtube.com/youtubei/v1/subscription/subscribe?prettyPrint=false";
const UNSUBSCRIBE_URL: &str =
    "https://music.youtube.com/youtubei/v1/subscription/unsubscribe?prettyPrint=false";
const CREATE_PLAYLIST_URL: &str =
    "https://music.youtube.com/youtubei/v1/playlist/create?prettyPrint=false";
const EDIT_PLAYLIST_URL: &str =
    "https://music.youtube.com/youtubei/v1/browse/edit_playlist?prettyPrint=false";
const DELETE_PLAYLIST_URL: &str =
    "https://music.youtube.com/youtubei/v1/playlist/delete?prettyPrint=false";
const GET_ADD_TO_PLAYLIST_URL: &str =
    "https://music.youtube.com/youtubei/v1/playlist/get_add_to_playlist?prettyPrint=false";
const YT_WEB_ORIGIN: &str = "https://www.youtube.com";
const YT_WEB_API_BASE: &str = "https://www.youtube.com/youtubei/v1/";
const YT_WEB_CLIENT_NAME: &str = "WEB";
const YT_WEB_CLIENT_VERSION: &str = "2.20261201.00.00";

const ORIGIN: &str = "https://music.youtube.com";
const CLIENT_NAME: &str = "WEB_REMIX";
const CLIENT_VERSION: &str = "1.20261201.01.00";
const DEFAULT_MIN_INTERVAL: Duration = Duration::from_millis(200);

const SEARCH_CACHE_TTL: Duration = Duration::from_secs(15 * 60);
const SUGGEST_CACHE_TTL: Duration = Duration::from_secs(60);
const HOME_CACHE_TTL: Duration = Duration::from_secs(10 * 60);
const EXPLORE_CACHE_TTL: Duration = Duration::from_secs(15 * 60);
const LIBRARY_CACHE_TTL: Duration = Duration::from_secs(5 * 60);
/// Default upper bound on tracks fetched across playlist / Liked Songs continuation pages.
pub const DEFAULT_MAX_PLAYLIST_TRACKS: usize = 10_000;
const ACCOUNT_CACHE_TTL: Duration = Duration::from_secs(5 * 60);
const HISTORY_CACHE_TTL: Duration = Duration::from_secs(3 * 60);
const METADATA_CACHE_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const RADIO_CACHE_TTL: Duration = Duration::from_secs(10 * 60);
const COVER_CACHE_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const COUNTERPART_CACHE_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const VIDEO_SEARCH_PARAMS: &str = "EgWKAQIQAWoKEAkQChAFEAMQBA==";
const SONGS_SEARCH_PARAMS: &str = "EgWKAQIIAWoKEAkQChAFEAMQBA==";
const LIBRARY_SEARCH_PARAMS: &str = "agIYAw==";
const UPLOADS_SEARCH_PARAMS: &str = "agIYBA==";

/// YouTube Music client backed by a pluggable [`HttpTransport`], disk cache, and rate limiter.
pub struct YtmClient<T: HttpTransport> {
    transport: T,
    cache: DiskCache,
    limiter: RateLimiter,
    cover_limiter: RateLimiter,
    search_enrich_limiter: RateLimiter,
    auth: RwLock<Option<AuthCookies>>,
    auth_epoch: AtomicU64,
    page_id: RwLock<Option<String>>,
    locale: RwLock<(String, String)>,
    on_cookie_rotate: RwLock<Option<CookieRotateHook>>,
    auth_refresher: RwLock<Option<AuthRefresher>>,
}

impl YtmClient<crate::http::DefaultHttpTransport> {
    /// Creates a production client using the platform default HTTP transport, disk cache, and rate limiter.
    pub fn new(cache_dir: impl Into<PathBuf>) -> Self {
        Self::with_transport(
            crate::http::DefaultHttpTransport::new(),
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
            cover_limiter: RateLimiter::new(min_interval.min(Duration::from_millis(25))),
            search_enrich_limiter: RateLimiter::new(min_interval.min(Duration::from_millis(80))),
            auth: RwLock::new(None),
            auth_epoch: AtomicU64::new(0),
            page_id: RwLock::new(None),
            locale: RwLock::new(("en".to_string(), "US".to_string())),
            on_cookie_rotate: RwLock::new(None),
            auth_refresher: RwLock::new(None),
        }
    }

    /// Registers a hook called whenever an authenticated response rotates `Set-Cookie` headers.
    pub fn set_cookie_rotate_hook(&self, hook: Option<CookieRotateHook>) {
        let mut guard = match self.on_cookie_rotate.write() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        *guard = hook;
    }

    /// Registers a hook invoked once when an authenticated request receives HTTP 401 or
    /// `loggedOut: true`, receiving the failed `Cookie` header snapshot.
    pub fn set_auth_refresher(&self, refresher: Option<AuthRefresher>) {
        let mut guard = match self.auth_refresher.write() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        *guard = refresher;
    }

    /// Returns a snapshot of the current authenticated cookies, if any.
    pub fn auth_cookies(&self) -> Option<AuthCookies> {
        self.auth_snapshot()
    }

    /// Merges rotated `Set-Cookie` headers in place without bumping `auth_epoch`, and notifies
    /// the registered cookie rotation hook if any cookie changed.
    pub fn update_rotated_cookies(&self, set_cookies: &[String]) -> Option<AuthCookies> {
        if set_cookies.is_empty() {
            return None;
        }
        let updated = {
            let mut guard = match self.auth.write() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            let current = guard.as_ref()?;
            let next = current.apply_set_cookies(set_cookies)?;
            *guard = Some(next.clone());
            next
        };
        let hook = match self.on_cookie_rotate.read() {
            Ok(g) => g.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        };
        if let Some(cb) = hook {
            cb(set_cookies);
        }
        Some(updated)
    }

    fn try_refresh_auth(&self, failed_auth: Option<&AuthCookies>) -> Option<AuthCookies> {
        let failed = failed_auth?;
        let refresher = match self.auth_refresher.read() {
            Ok(g) => g.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }?;
        refresher(failed.cookie_header())
    }

    /// Checks whether the current cookies actually yield a signed-in account menu without
    /// triggering the refresh hook or caching the result.
    pub fn probe_authenticated_account(&self) -> Result<bool, SourceError> {
        if !self.is_authenticated() {
            return Ok(false);
        }
        let payload = json!({
            "context": self.innertube_context(),
            "deviceTheme": "DEVICE_THEME_SUPPORTED",
            "userInterfaceTheme": "USER_INTERFACE_THEME_DARK",
        });
        match self.post_innertube_raw(ACCOUNT_MENU_URL, &payload, &self.limiter, true, false) {
            Ok(root) => Ok(!is_logged_out_response(&root) && parse_account_info(&root).is_some()),
            Err(SourceError::AuthRequired) => Ok(false),
            Err(err) => Err(err),
        }
    }

    /// Updates the InnerTube content language (`hl`) and country (`gl`) for subsequent requests.
    pub fn set_locale(&self, hl: &str, gl: &str) {
        let clean_hl = hl.trim();
        let clean_gl = gl.trim();
        let next = (
            if clean_hl.is_empty() { "en" } else { clean_hl }.to_string(),
            if clean_gl.is_empty() { "US" } else { clean_gl }.to_string(),
        );
        let mut guard = match self.locale.write() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        if *guard != next {
            *guard = next;
            self.bump_cache_epoch();
        }
    }

    /// Returns the currently configured InnerTube `(hl, gl)` locale pair.
    pub fn locale(&self) -> (String, String) {
        let guard = match self.locale.read() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.clone()
    }

    /// Updates or clears the authenticated session cookies used on InnerTube requests.
    pub fn set_auth_cookies(&self, auth: Option<AuthCookies>) {
        let mut guard = match self.auth.write() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        *guard = auth;
        self.bump_cache_epoch();
    }

    /// Sets or clears the delegated Brand Account `pageId` (`X-Goog-PageId` / `onBehalfOfUser`).
    pub fn set_page_id(&self, page_id: Option<String>) {
        let clean = page_id
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let mut guard = match self.page_id.write() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        if *guard != clean {
            *guard = clean;
            self.bump_cache_epoch();
        }
    }

    /// Returns the active delegated Brand Account `pageId` if selected.
    pub fn page_id(&self) -> Option<String> {
        let guard = match self.page_id.read() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.clone()
    }

    fn bump_cache_epoch(&self) {
        self.auth_epoch.fetch_add(1, Ordering::Relaxed);
    }

    /// Returns true if authenticated cookies are currently configured.
    pub fn is_authenticated(&self) -> bool {
        let guard = match self.auth.read() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.is_some()
    }

    /// Returns a non-reversible `(account_fingerprint, page_id)` identity tuple when signed in.
    pub fn account_scope(&self) -> Option<(String, String)> {
        let auth = self.auth_snapshot()?;
        let fp = auth.account_fingerprint()?;
        Some((fp, self.page_id().unwrap_or_default()))
    }

    fn post_innertube_anonymous(&self, url: &str, payload: &Value) -> Result<Value, SourceError> {
        let (_, gl) = self.locale();
        let headers = [
            ("Origin", ORIGIN),
            ("Referer", "https://music.youtube.com/"),
            ("X-Origin", ORIGIN),
            ("X-YouTube-Client-Name", "67"),
            ("X-YouTube-Client-Version", CLIENT_VERSION),
            ("Accept-Language", "en-US,en;q=0.9"),
        ];
        let mut stripped = payload.clone();
        if let Some(ctx_obj) = stripped.get_mut("context").and_then(Value::as_object_mut) {
            ctx_obj.remove("user");
            if let Some(client_obj) = ctx_obj.get_mut("client").and_then(Value::as_object_mut) {
                client_obj.insert("hl".to_string(), Value::String("en".to_string()));
                client_obj.insert("gl".to_string(), Value::String(gl));
            }
        }
        let body = serde_json::to_string(&stripped)?;
        let resp = self.transport.post_json(url, &headers, &body)?;
        check_response_safety(resp.status, &resp.body)?;
        Ok(serde_json::from_str(&resp.body)?)
    }

    fn anonymous_search_filtered(
        &self,
        namespace: &str,
        query: &str,
        params: &str,
        videos: bool,
    ) -> Result<Vec<TrackSummary>, SourceError> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        let (_, gl) = self.locale();
        let cache_key = format!("v1:{gl}:{}", trimmed.to_ascii_lowercase());
        if let Some(cached) = self
            .cache
            .get_json::<Vec<TrackSummary>>(namespace, &cache_key)
        {
            return Ok(cached);
        }
        let payload = json!({
            "context": {
                "client": {
                    "clientName": CLIENT_NAME,
                    "clientVersion": CLIENT_VERSION,
                    "hl": "en",
                    "gl": gl,
                }
            },
            "query": trimmed,
            "params": params,
        });
        let root = self.post_innertube_anonymous(SEARCH_URL, &payload)?;
        let results = parse_search_results(&root);
        let tracks = if videos {
            if results.videos.is_empty() {
                results.tracks
            } else {
                results.videos
            }
        } else {
            results.tracks
        };
        if let Err(err) = self
            .cache
            .put_json(namespace, &cache_key, SEARCH_CACHE_TTL, &tracks)
        {
            warn!("failed to cache anonymous search results: {err}");
        }
        Ok(tracks)
    }

    /// Searches YouTube Music songs anonymously in English, bypassing the shared account limiter.
    pub fn search_songs_anonymous(&self, query: &str) -> Result<Vec<TrackSummary>, SourceError> {
        self.anonymous_search_filtered("search_anon_songs", query, SONGS_SEARCH_PARAMS, false)
    }

    /// Searches YouTube Music videos anonymously in English, bypassing the shared account limiter.
    pub fn search_videos_anonymous(&self, query: &str) -> Result<Vec<TrackSummary>, SourceError> {
        self.anonymous_search_filtered("search_anon_videos", query, VIDEO_SEARCH_PARAMS, true)
    }

    /// Performs a full anonymous search (unfiltered + songs/videos) without sending account cookies.
    pub fn search_anonymous(&self, query: &str) -> Result<SearchResults, SourceError> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Err(SourceError::InvalidInput(
                "search query cannot be empty".to_string(),
            ));
        }
        let (hl, gl) = self.locale();
        let cache_key = format!("v5:anon:{hl}:{gl}:{}", trimmed.to_ascii_lowercase());
        if let Some(mut cached) = self.cache.get_json::<SearchResults>("search", &cache_key) {
            cached.from_cache = true;
            return Ok(cached);
        }
        let payload = json!({
            "context": {
                "client": {
                    "clientName": CLIENT_NAME,
                    "clientVersion": CLIENT_VERSION,
                    "hl": hl,
                    "gl": gl,
                }
            },
            "query": trimmed,
        });
        let root = self.post_innertube_anonymous(SEARCH_URL, &payload)?;
        let mut results = parse_search_results(&root);
        if results.tracks.is_empty() || results.tracks.iter().any(|t| t.duration_secs.is_none()) {
            if let Ok(songs) = self.search_songs_anonymous(trimmed) {
                if !songs.is_empty() {
                    results.tracks = songs;
                }
            }
        }
        if results.videos.is_empty() {
            if let Ok(videos) = self.search_videos_anonymous(trimmed) {
                if !videos.is_empty() {
                    results.videos = videos;
                }
            }
        }
        if let Err(err) = self
            .cache
            .put_json("search", &cache_key, SEARCH_CACHE_TTL, &results)
        {
            warn!("failed to cache anonymous search page: {err}");
        }
        Ok(results)
    }

    fn is_liked_playlist_id(trimmed: &str) -> bool {
        trimmed == "LM" || trimmed == "FEmusic_liked_videos"
    }

    fn playlist_cache_target(&self, trimmed: &str) -> (&'static str, String) {
        let epoch = self.auth_epoch.load(Ordering::Relaxed);
        if Self::is_liked_playlist_id(trimmed) {
            ("library", format!("v2:liked_songs:{epoch}"))
        } else {
            let browse_id = normalize_playlist_browse_id(trimmed);
            (
                "playlists",
                format!("v2:{}:{epoch}:{browse_id}", self.auth_scope()),
            )
        }
    }

    /// Fetches the first page of a playlist (or `"LM"` Liked Songs), serving a complete
    /// `v2:` cached copy when available (`continuation == None`).
    pub fn get_playlist_first_page(&self, id: &PlaylistId) -> Result<PlaylistDetail, SourceError> {
        let trimmed = id.0.trim();
        if trimmed.is_empty() {
            return Err(SourceError::InvalidInput(
                "playlist id cannot be empty".to_string(),
            ));
        }
        let is_liked = Self::is_liked_playlist_id(trimmed);
        if is_liked {
            self.require_auth()?;
        }
        let (bucket, cache_key) = self.playlist_cache_target(trimmed);
        if let Some(mut cached) = self.cache.get_json::<PlaylistDetail>(bucket, &cache_key) {
            debug!("playlist cache hit for `{cache_key}`");
            cached.id = PlaylistId(if is_liked {
                "LM".to_string()
            } else {
                trimmed.to_string()
            });
            cached.continuation = None;
            return Ok(cached);
        }

        let browse_id = if is_liked {
            "FEmusic_liked_videos".to_string()
        } else {
            normalize_playlist_browse_id(trimmed)
        };
        let payload = json!({
            "context": self.innertube_context(),
            "browseId": browse_id,
        });
        let root = if is_liked {
            self.post_innertube(BROWSE_URL, &payload)?
        } else {
            self.post_innertube_public(BROWSE_URL, &payload)?
        };
        let detail = parse_playlist_detail(
            if is_liked { "LM" } else { trimmed },
            if is_liked { "Liked Songs" } else { "Playlist" },
            &root,
        );
        if detail.continuation.is_none() && !detail.tracks.is_empty() {
            self.cache_complete_playlist(id, &detail);
        }
        Ok(detail)
    }

    /// Fetches one continuation page of tracks for a playlist or Liked Songs.
    pub fn get_playlist_continuation(
        &self,
        id: &PlaylistId,
        token: &str,
    ) -> Result<PlaylistPage, SourceError> {
        let trimmed = id.0.trim();
        if trimmed.is_empty() {
            return Err(SourceError::InvalidInput(
                "playlist id cannot be empty".to_string(),
            ));
        }
        let tok = token.trim();
        if tok.is_empty() {
            return Err(SourceError::InvalidInput(
                "playlist continuation token cannot be empty".to_string(),
            ));
        }
        let is_liked = Self::is_liked_playlist_id(trimmed);
        if is_liked {
            self.require_auth()?;
        }
        let encoded_tok = percent_encode_query_component(tok);
        let cont_url =
            format!("{BROWSE_URL}&ctoken={encoded_tok}&continuation={encoded_tok}&type=next");
        let cont_payload = json!({
            "context": self.innertube_context(),
            "continuation": tok,
        });
        let page = if is_liked {
            self.post_innertube(&cont_url, &cont_payload)?
        } else {
            self.post_innertube_public(&cont_url, &cont_payload)?
        };
        let parsed = parse_playlist_detail(trimmed, "", &page);
        let mut set_video_ids = parsed.set_video_ids;
        set_video_ids.resize(parsed.tracks.len(), None);
        Ok(PlaylistPage {
            tracks: parsed.tracks,
            set_video_ids,
            continuation: parsed.continuation,
        })
    }

    /// Stores a complete (`continuation: None`, non-empty) playlist detail in the `v2:` cache.
    pub fn cache_complete_playlist(&self, id: &PlaylistId, detail: &PlaylistDetail) {
        if detail.tracks.is_empty() {
            return;
        }
        let trimmed = id.0.trim();
        if trimmed.is_empty() {
            return;
        }
        let (bucket, cache_key) = self.playlist_cache_target(trimmed);
        let mut stored = detail.clone();
        stored.continuation = None;
        if let Err(err) = self
            .cache
            .put_json(bucket, &cache_key, LIBRARY_CACHE_TTL, &stored)
        {
            warn!("failed to cache playlist metadata for `{cache_key}`: {err}");
        }
    }

    fn fetch_playlist_complete(
        &self,
        id: &PlaylistId,
        max_tracks: usize,
    ) -> Result<PlaylistDetail, SourceError> {
        let mut detail = self.get_playlist_first_page(id)?;
        let mut next_token = detail.continuation.take();
        let mut seen_tokens: HashSet<String> = HashSet::new();

        while let Some(token) = next_token.take() {
            if detail.tracks.len() >= max_tracks || !seen_tokens.insert(token.clone()) {
                break;
            }
            let page = self.get_playlist_continuation(id, &token)?;
            if page.tracks.is_empty() {
                break;
            }
            let remaining = max_tracks.saturating_sub(detail.tracks.len());
            let take_n = page.tracks.len().min(remaining);
            detail.tracks.extend(page.tracks.into_iter().take(take_n));
            let mut page_sets = page.set_video_ids;
            page_sets.resize(take_n, None);
            detail
                .set_video_ids
                .extend(page_sets.into_iter().take(take_n));
            next_token = page.continuation;
        }

        if detail.tracks.len() > max_tracks {
            detail.tracks.truncate(max_tracks);
            detail.set_video_ids.truncate(max_tracks);
        }
        detail.continuation = None;
        if !detail.tracks.is_empty() {
            self.cache_complete_playlist(id, &detail);
        }
        Ok(detail)
    }

    /// Reads an uncached playlist (or `"LM"` Liked Music) following continuation pages up to `max_tracks`.
    pub fn get_playlist_full(
        &self,
        id: &PlaylistId,
        max_tracks: usize,
    ) -> Result<PlaylistDetail, SourceError> {
        let trimmed = id.0.trim();
        if trimmed.is_empty() {
            return Err(SourceError::InvalidInput(
                "playlist id cannot be empty".to_string(),
            ));
        }
        let is_liked = Self::is_liked_playlist_id(trimmed);
        let browse_id = if is_liked {
            "FEmusic_liked_videos".to_string()
        } else {
            normalize_playlist_browse_id(trimmed)
        };
        let payload = json!({
            "context": self.innertube_context(),
            "browseId": browse_id,
        });
        let root = self.post_innertube(BROWSE_URL, &payload)?;
        let mut detail = parse_playlist_detail(
            if is_liked { "LM" } else { trimmed },
            if is_liked { "Liked Songs" } else { "Playlist" },
            &root,
        );
        let mut seen_tokens: HashSet<String> = HashSet::new();
        let mut next_token = detail.continuation.take();

        while let Some(token) = next_token.take() {
            if detail.tracks.len() >= max_tracks || !seen_tokens.insert(token.clone()) {
                break;
            }
            let page = self.get_playlist_continuation(id, &token)?;
            if page.tracks.is_empty() {
                break;
            }
            let remaining = max_tracks.saturating_sub(detail.tracks.len());
            let take_n = page.tracks.len().min(remaining);
            detail.tracks.extend(page.tracks.into_iter().take(take_n));
            let mut page_sets = page.set_video_ids;
            page_sets.resize(take_n, None);
            detail
                .set_video_ids
                .extend(page_sets.into_iter().take(take_n));
            next_token = page.continuation;
        }

        if detail.tracks.len() > max_tracks {
            detail.tracks.truncate(max_tracks);
            detail.set_video_ids.truncate(max_tracks);
        }
        detail.continuation = None;
        Ok(detail)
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

    fn auth_scope(&self) -> String {
        if !self.is_authenticated() {
            return "anon".to_string();
        }
        match self.page_id() {
            Some(pid) => format!("auth:p_{}", sanitize_scope_id(&pid)),
            None => "auth".to_string(),
        }
    }

    fn require_auth(&self) -> Result<(), SourceError> {
        if self.is_authenticated() {
            Ok(())
        } else {
            Err(SourceError::AuthRequired)
        }
    }

    fn innertube_context(&self) -> Value {
        let (hl, gl) = self.locale();
        let mut ctx = json!({
            "client": {
                "clientName": CLIENT_NAME,
                "clientVersion": CLIENT_VERSION,
                "hl": hl,
                "gl": gl
            }
        });
        if self.is_authenticated() {
            if let Some(pid) = self.page_id() {
                if let Some(obj) = ctx.as_object_mut() {
                    obj.insert("user".to_string(), json!({ "onBehalfOfUser": pid }));
                }
            }
        }
        ctx
    }

    fn post_innertube(&self, url: &str, payload: &Value) -> Result<Value, SourceError> {
        self.post_innertube_raw(url, payload, &self.limiter, true, true)
    }

    fn post_innertube_public(&self, url: &str, payload: &Value) -> Result<Value, SourceError> {
        self.post_innertube_public_with_limiter(url, payload, &self.limiter)
    }

    fn post_innertube_public_with_limiter(
        &self,
        url: &str,
        payload: &Value,
        limiter: &RateLimiter,
    ) -> Result<Value, SourceError> {
        match self.post_innertube_raw(url, payload, limiter, true, true) {
            Err(SourceError::AuthRequired) if self.auth_snapshot().is_some() => {
                warn!(
                    "InnerTube returned HTTP 401 for public endpoint {url}; retrying without auth"
                );
                self.post_innertube_raw(url, payload, limiter, false, false)
            }
            other => other,
        }
    }

    fn post_innertube_raw(
        &self,
        url: &str,
        payload: &Value,
        limiter: &RateLimiter,
        with_auth: bool,
        allow_refresh: bool,
    ) -> Result<Value, SourceError> {
        limiter.acquire();

        let (hl, gl) = self.locale();
        let accept_lang = format!("{hl}-{gl},{hl};q=0.9");
        let mut header_owned: Vec<(&str, String)> = vec![
            ("Origin", ORIGIN.to_string()),
            ("Referer", format!("{ORIGIN}/")),
            ("X-Origin", ORIGIN.to_string()),
            ("X-YouTube-Client-Name", "67".to_string()),
            ("X-YouTube-Client-Version", CLIENT_VERSION.to_string()),
            ("Accept-Language", accept_lang),
        ];

        let used_auth = if with_auth {
            self.auth_snapshot()
        } else {
            None
        };
        if let Some(ref auth) = used_auth {
            header_owned.push(("Cookie", auth.cookie_header().to_string()));
            header_owned.push(("X-Goog-AuthUser", "0".to_string()));
            if let Some(pid) = self.page_id() {
                header_owned.push(("X-Goog-PageId", pid));
            }
            if let Some(sapi_hdr) = auth.current_sapisidhash(ORIGIN) {
                header_owned.push(("Authorization", sapi_hdr));
            }
        }

        let headers: Vec<(&str, &str)> =
            header_owned.iter().map(|(k, v)| (*k, v.as_str())).collect();

        let body = if !with_auth && payload.pointer("/context/user").is_some() {
            let mut stripped = payload.clone();
            if let Some(ctx_obj) = stripped.get_mut("context").and_then(Value::as_object_mut) {
                ctx_obj.remove("user");
            }
            serde_json::to_string(&stripped)?
        } else {
            serde_json::to_string(payload)?
        };
        let resp =
            self.transport
                .send_request("POST", url, &headers, Some(body.as_bytes()), true)?;
        if with_auth && !resp.set_cookies.is_empty() {
            let _ = self.update_rotated_cookies(&resp.set_cookies);
        }
        let resp_body = String::from_utf8_lossy(&resp.bytes);
        if let Err(err) = check_response_safety(resp.status, &resp_body) {
            if matches!(err, SourceError::AuthRequired)
                && with_auth
                && allow_refresh
                && self.try_refresh_auth(used_auth.as_ref()).is_some()
            {
                return self.post_innertube_raw(url, payload, limiter, true, false);
            }
            return Err(err);
        }
        let parsed: Value = serde_json::from_str(&resp_body)?;
        if with_auth && used_auth.is_some() && is_logged_out_response(&parsed) {
            if allow_refresh && self.try_refresh_auth(used_auth.as_ref()).is_some() {
                return self.post_innertube_raw(url, payload, limiter, true, false);
            }
            return Err(SourceError::AuthRequired);
        }
        Ok(parsed)
    }

    fn post_youtube_web(&self, endpoint: &str, extra_body: &Value) -> Result<Value, SourceError> {
        self.post_youtube_web_inner(endpoint, extra_body, true)
    }

    fn post_youtube_web_inner(
        &self,
        endpoint: &str,
        extra_body: &Value,
        allow_refresh: bool,
    ) -> Result<Value, SourceError> {
        self.limiter.acquire();

        let (hl, gl) = self.locale();
        let accept_lang = format!("{hl}-{gl},{hl};q=0.9");
        let mut header_owned: Vec<(&str, String)> = vec![
            ("Origin", YT_WEB_ORIGIN.to_string()),
            ("Referer", format!("{YT_WEB_ORIGIN}/")),
            ("X-Origin", YT_WEB_ORIGIN.to_string()),
            ("X-YouTube-Client-Name", "1".to_string()),
            (
                "X-YouTube-Client-Version",
                YT_WEB_CLIENT_VERSION.to_string(),
            ),
            ("Accept-Language", accept_lang),
        ];

        let used_auth = self.auth_snapshot();
        let active_page_id = if let Some(ref auth) = used_auth {
            header_owned.push(("Cookie", auth.cookie_header().to_string()));
            header_owned.push(("X-Goog-AuthUser", "0".to_string()));
            let pid = self.page_id();
            if let Some(ref p) = pid {
                header_owned.push(("X-Goog-PageId", p.clone()));
            }
            if let Some(sapi_hdr) = auth.current_sapisidhash(YT_WEB_ORIGIN) {
                header_owned.push(("Authorization", sapi_hdr));
            }
            pid
        } else {
            None
        };

        let mut payload_map = extra_body.as_object().cloned().unwrap_or_default();
        let mut ctx_val = json!({
            "client": {
                "clientName": YT_WEB_CLIENT_NAME,
                "clientVersion": YT_WEB_CLIENT_VERSION,
                "hl": hl,
                "gl": gl
            }
        });
        if let Some(pid) = active_page_id {
            if let Some(obj) = ctx_val.as_object_mut() {
                obj.insert("user".to_string(), json!({ "onBehalfOfUser": pid }));
            }
        }
        payload_map.insert("context".to_string(), ctx_val);

        let url = format!("{YT_WEB_API_BASE}{endpoint}?prettyPrint=false");
        let headers: Vec<(&str, &str)> =
            header_owned.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let body = serde_json::to_string(&Value::Object(payload_map))?;
        let resp =
            self.transport
                .send_request("POST", &url, &headers, Some(body.as_bytes()), true)?;
        if used_auth.is_some() && !resp.set_cookies.is_empty() {
            let _ = self.update_rotated_cookies(&resp.set_cookies);
        }
        let resp_body = String::from_utf8_lossy(&resp.bytes);
        if let Err(err) = check_response_safety(resp.status, &resp_body) {
            if matches!(err, SourceError::AuthRequired)
                && used_auth.is_some()
                && allow_refresh
                && self.try_refresh_auth(used_auth.as_ref()).is_some()
            {
                return self.post_youtube_web_inner(endpoint, extra_body, false);
            }
            return Err(err);
        }
        let parsed: Value = serde_json::from_str(&resp_body)?;
        if used_auth.is_some() && is_logged_out_response(&parsed) {
            if allow_refresh && self.try_refresh_auth(used_auth.as_ref()).is_some() {
                return self.post_youtube_web_inner(endpoint, extra_body, false);
            }
            return Err(SourceError::AuthRequired);
        }
        Ok(parsed)
    }

    fn fetch_browse_feed(
        &self,
        namespace: &str,
        browse_id: &str,
        params: Option<&str>,
        ttl: Duration,
    ) -> Result<HomeFeed, SourceError> {
        let (hl, gl) = self.locale();
        let params_clean = params.map(str::trim).filter(|p| !p.is_empty());
        let cache_key = match params_clean {
            Some(p) => format!("v4:{}:{hl}:{gl}:{browse_id}:{p}", self.auth_scope()),
            None => format!("v4:{}:{hl}:{gl}:{browse_id}", self.auth_scope()),
        };
        if let Some(mut cached) = self.cache.get_json::<HomeFeed>(namespace, &cache_key) {
            cached.from_cache = true;
            debug!("{namespace} cache hit");
            return Ok(cached);
        }

        let mut payload = json!({
            "context": self.innertube_context(),
            "browseId": browse_id,
        });
        if let (Some(p), Some(obj)) = (params_clean, payload.as_object_mut()) {
            obj.insert("params".to_string(), Value::String(p.to_string()));
        }
        let root = self.post_innertube_public(BROWSE_URL, &payload)?;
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
        let (hl, gl) = self.locale();
        let cache_key = format!(
            "v5:{}:{hl}:{gl}:{}",
            self.auth_scope(),
            trimmed.to_ascii_lowercase()
        );
        if let Some(mut cached) = self.cache.get_json::<SearchResults>("search", &cache_key) {
            cached.from_cache = true;
            debug!("search cache hit for `{trimmed}`");
            return Ok(cached);
        }

        let payload = json!({
            "context": self.innertube_context(),
            "query": trimmed,
        });
        let root = self.post_innertube_public(SEARCH_URL, &payload)?;
        let mut results = parse_search_results(&root);

        let need_songs =
            results.tracks.is_empty() || results.tracks.iter().any(|t| t.duration_secs.is_none());
        let need_videos = results.videos.is_empty();

        let (songs_res, videos_res) = if need_songs
            && need_videos
            && self.search_enrich_limiter.min_interval() > Duration::ZERO
        {
            let songs_payload = json!({
                "context": self.innertube_context(),
                "query": trimmed,
                "params": SONGS_SEARCH_PARAMS,
            });
            let videos_payload = json!({
                "context": self.innertube_context(),
                "query": trimmed,
                "params": VIDEO_SEARCH_PARAMS,
            });
            std::thread::scope(|s| {
                let h_songs = s.spawn(|| {
                    self.post_innertube_public_with_limiter(
                        SEARCH_URL,
                        &songs_payload,
                        &self.search_enrich_limiter,
                    )
                });
                let h_videos = s.spawn(|| {
                    self.post_innertube_public_with_limiter(
                        SEARCH_URL,
                        &videos_payload,
                        &self.search_enrich_limiter,
                    )
                });
                (
                    h_songs.join().unwrap_or_else(|_| {
                        Err(SourceError::Parse("songs enrich panicked".into()))
                    }),
                    h_videos.join().unwrap_or_else(|_| {
                        Err(SourceError::Parse("videos enrich panicked".into()))
                    }),
                )
            })
        } else {
            let s_res = if need_songs {
                let songs_payload = json!({
                    "context": self.innertube_context(),
                    "query": trimmed,
                    "params": SONGS_SEARCH_PARAMS,
                });
                Some(self.post_innertube_public_with_limiter(
                    SEARCH_URL,
                    &songs_payload,
                    &self.search_enrich_limiter,
                ))
            } else {
                None
            };
            let v_res = if need_videos {
                let videos_payload = json!({
                    "context": self.innertube_context(),
                    "query": trimmed,
                    "params": VIDEO_SEARCH_PARAMS,
                });
                Some(self.post_innertube_public_with_limiter(
                    SEARCH_URL,
                    &videos_payload,
                    &self.search_enrich_limiter,
                ))
            } else {
                None
            };
            (
                s_res.unwrap_or(Ok(Value::Null)),
                v_res.unwrap_or(Ok(Value::Null)),
            )
        };

        if need_songs {
            match songs_res {
                Ok(songs_root) => {
                    let songs_results = parse_search_results(&songs_root);
                    if !songs_results.tracks.is_empty() {
                        results.tracks = merge_search_tracks(results.tracks, songs_results.tracks);
                    }
                    if results.tracks_continuation.is_none()
                        || results
                            .tracks_continuation
                            .as_deref()
                            .is_some_and(|t| t.starts_with("params:"))
                    {
                        if let Some(next_tok) = songs_results.tracks_continuation {
                            results.tracks_continuation = Some(next_tok);
                        }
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

        if need_videos {
            match videos_res {
                Ok(videos_root) => {
                    let videos_results = parse_search_results(&videos_root);
                    let mut seen_ids: HashSet<String> =
                        results.videos.iter().map(|t| t.id.0.clone()).collect();
                    for cand in videos_results
                        .videos
                        .into_iter()
                        .chain(videos_results.tracks)
                    {
                        if seen_ids.insert(cand.id.0.clone()) {
                            results.videos.push(cand);
                        }
                    }
                    if results.videos_continuation.is_none() {
                        results.videos_continuation = videos_results
                            .videos_continuation
                            .or(videos_results.tracks_continuation);
                    }
                }
                Err(err @ (SourceError::RateLimited | SourceError::BlockedByChallenge(_))) => {
                    return Err(err);
                }
                Err(err) => {
                    debug!("videos-filtered search enrichment skipped: {err}");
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

    fn search_scoped(&self, query: &str, scope: SearchScope) -> Result<SearchResults, SourceError> {
        let params = match scope {
            SearchScope::Everywhere => return self.search(query),
            SearchScope::Library => LIBRARY_SEARCH_PARAMS,
            SearchScope::Uploads => UPLOADS_SEARCH_PARAMS,
        };
        self.require_auth()?;
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Err(SourceError::InvalidInput(
                "search query cannot be empty".to_string(),
            ));
        }
        let scope_tag = match scope {
            SearchScope::Everywhere => "all",
            SearchScope::Library => "lib",
            SearchScope::Uploads => "up",
        };
        let (hl, gl) = self.locale();
        let cache_key = format!(
            "v4:{}:{hl}:{gl}:{scope_tag}:{}:{}",
            self.auth_scope(),
            self.auth_epoch.load(Ordering::Relaxed),
            trimmed.to_ascii_lowercase()
        );
        if let Some(mut cached) = self.cache.get_json::<SearchResults>("search", &cache_key) {
            cached.from_cache = true;
            return Ok(cached);
        }

        let payload = json!({
            "context": self.innertube_context(),
            "query": trimmed,
            "params": params,
        });
        let root = if matches!(scope, SearchScope::Library | SearchScope::Uploads) {
            self.post_innertube(SEARCH_URL, &payload)?
        } else {
            self.post_innertube_public(SEARCH_URL, &payload)?
        };
        let mut results = parse_search_results(&root);
        results.from_cache = false;
        if let Err(err) = self
            .cache
            .put_json("search", &cache_key, SEARCH_CACHE_TTL, &results)
        {
            warn!("failed to cache scoped search results: {err}");
        }
        Ok(results)
    }

    fn get_search_continuation(&self, query: &str, token: &str) -> Result<SearchPage, SourceError> {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            return Err(SourceError::InvalidInput(
                "search continuation token cannot be empty".to_string(),
            ));
        }
        let payload = if let Some(params) = trimmed.strip_prefix("params:") {
            let clean_query = query.trim();
            if clean_query.is_empty() {
                return Err(SourceError::InvalidInput(
                    "search query cannot be empty".to_string(),
                ));
            }
            json!({
                "context": self.innertube_context(),
                "query": clean_query,
                "params": params,
            })
        } else {
            json!({
                "context": self.innertube_context(),
                "continuation": trimmed,
            })
        };
        let root = self.post_innertube_public(SEARCH_URL, &payload)?;
        Ok(parse_search_page(&root))
    }

    fn get_search_suggestions(&self, query: &str) -> Result<SearchSuggestions, SourceError> {
        let trimmed = query.trim();
        if trimmed.is_empty() && !self.is_authenticated() {
            return Ok(SearchSuggestions::default());
        }
        let (hl, gl) = self.locale();
        let cache_key = if trimmed.is_empty() {
            None
        } else {
            Some(format!(
                "v2:{}:{hl}:{gl}:{}",
                self.auth_scope(),
                trimmed.to_ascii_lowercase()
            ))
        };
        if let Some(ref key) = cache_key {
            if let Some(cached) = self.cache.get_json::<SearchSuggestions>("suggest", key) {
                return Ok(cached);
            }
        }

        let payload = json!({
            "context": self.innertube_context(),
            "input": query,
        });
        let root = self.post_innertube_public_with_limiter(
            SUGGEST_URL,
            &payload,
            &self.search_enrich_limiter,
        )?;
        let parsed = parse_search_suggestions(&root);
        if let Some(ref key) = cache_key {
            if let Err(err) = self
                .cache
                .put_json("suggest", key, SUGGEST_CACHE_TTL, &parsed)
            {
                warn!("failed to cache search suggestions: {err}");
            }
        }
        Ok(parsed)
    }

    fn forget_search_suggestion(&self, token: &str) -> Result<(), SourceError> {
        self.require_auth()?;
        let trimmed = token.trim();
        if trimmed.is_empty() {
            return Err(SourceError::InvalidInput(
                "feedback token cannot be empty".to_string(),
            ));
        }
        let payload = json!({
            "context": self.innertube_context(),
            "feedbackTokens": [trimmed],
        });
        let _ = self.post_innertube(FEEDBACK_URL, &payload)?;
        Ok(())
    }

    fn get_home(&self) -> Result<HomeFeed, SourceError> {
        self.get_home_page(None)
    }

    fn get_home_page(&self, params: Option<&str>) -> Result<HomeFeed, SourceError> {
        self.fetch_browse_feed("home", "FEmusic_home", params, HOME_CACHE_TTL)
    }

    fn get_home_continuation(&self, token: &str) -> Result<HomeFeed, SourceError> {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            return Err(SourceError::InvalidInput(
                "home continuation token cannot be empty".to_string(),
            ));
        }
        let (hl, gl) = self.locale();
        let cache_key = format!("cont:{}:{hl}:{gl}:{}", self.auth_scope(), trimmed);
        if let Some(mut cached) = self.cache.get_json::<HomeFeed>("home", &cache_key) {
            cached.from_cache = true;
            return Ok(cached);
        }
        let payload = json!({
            "context": self.innertube_context(),
            "continuation": trimmed,
        });
        let encoded_tok = percent_encode_query_component(trimmed);
        let cont_url =
            format!("{BROWSE_URL}&ctoken={encoded_tok}&continuation={encoded_tok}&type=next");
        let root = self.post_innertube_public(&cont_url, &payload)?;
        let mut feed = parse_home_feed(&root);
        feed.from_cache = false;
        if let Err(err) = self
            .cache
            .put_json("home", &cache_key, HOME_CACHE_TTL, &feed)
        {
            warn!("failed to cache home continuation: {err}");
        }
        Ok(feed)
    }

    fn get_explore(&self) -> Result<HomeFeed, SourceError> {
        self.fetch_browse_feed("explore", "FEmusic_explore", None, EXPLORE_CACHE_TTL)
    }

    fn get_mood_categories(&self) -> Result<Vec<MoodGroup>, SourceError> {
        let (hl, gl) = self.locale();
        let cache_key = format!("categories:{}:{hl}:{gl}", self.auth_scope());
        if let Some(cached) = self.cache.get_json::<Vec<MoodGroup>>("moods", &cache_key) {
            return Ok(cached);
        }
        let payload = json!({
            "context": self.innertube_context(),
            "browseId": "FEmusic_moods_and_genres",
        });
        let root = self.post_innertube_public(BROWSE_URL, &payload)?;
        let groups = parse_mood_groups(&root);
        if let Err(err) = self
            .cache
            .put_json("moods", &cache_key, EXPLORE_CACHE_TTL, &groups)
        {
            warn!("failed to cache mood categories: {err}");
        }
        Ok(groups)
    }

    fn get_mood_playlists(&self, params: &str) -> Result<MoodPage, SourceError> {
        let trimmed = params.trim();
        if trimmed.is_empty() {
            return Err(SourceError::InvalidInput(
                "mood params cannot be empty".to_string(),
            ));
        }
        let (hl, gl) = self.locale();
        let cache_key = format!("page:{}:{hl}:{gl}:{}", self.auth_scope(), trimmed);
        if let Some(cached) = self.cache.get_json::<MoodPage>("moods", &cache_key) {
            return Ok(cached);
        }
        let payload = json!({
            "context": self.innertube_context(),
            "browseId": "FEmusic_moods_and_genres_category",
            "params": trimmed,
        });
        let root = self.post_innertube_public(BROWSE_URL, &payload)?;
        let title = find_header_renderer(&root)
            .map(|h| collect_runs_text(h.get("title")))
            .unwrap_or_default();
        let feed = parse_home_feed(&root);
        let page = MoodPage {
            params: trimmed.to_string(),
            title,
            sections: feed.sections,
        };
        if let Err(err) = self
            .cache
            .put_json("moods", &cache_key, EXPLORE_CACHE_TTL, &page)
        {
            warn!("failed to cache mood playlists: {err}");
        }
        Ok(page)
    }

    fn get_related(&self, id: &TrackId) -> Result<Vec<HomeSection>, SourceError> {
        let trimmed = id.0.trim();
        if trimmed.is_empty() {
            return Err(SourceError::InvalidInput(
                "track id cannot be empty".to_string(),
            ));
        }
        let cache_key = format!("{}:{trimmed}", self.auth_scope());
        if let Some(cached) = self
            .cache
            .get_json::<Vec<HomeSection>>("related", &cache_key)
        {
            return Ok(cached);
        }
        let next_payload = json!({
            "context": self.innertube_context(),
            "videoId": trimmed,
            "isAudioOnly": true,
        });
        let next_root = self.post_innertube_public(NEXT_URL, &next_payload)?;
        let Some(browse_id) = find_related_browse_id(&next_root) else {
            let _ = self.cache.put_json(
                "related",
                &cache_key,
                RADIO_CACHE_TTL,
                &Vec::<HomeSection>::new(),
            );
            return Ok(Vec::new());
        };
        let browse_payload = json!({
            "context": self.innertube_context(),
            "browseId": browse_id,
        });
        let browse_root = self.post_innertube_public(BROWSE_URL, &browse_payload)?;
        let sections = parse_home_feed(&browse_root).sections;
        if let Err(err) = self
            .cache
            .put_json("related", &cache_key, RADIO_CACHE_TTL, &sections)
        {
            warn!("failed to cache related sections: {err}");
        }
        Ok(sections)
    }

    fn get_account_info(&self) -> Result<Option<AccountInfo>, SourceError> {
        if !self.is_authenticated() {
            return Ok(None);
        }
        let cache_key = format!("me:{}", self.auth_epoch.load(Ordering::Relaxed));
        if let Some(cached) = self.cache.get_json::<AccountInfo>("account", &cache_key) {
            return Ok(Some(cached));
        }
        let payload = json!({
            "context": self.innertube_context(),
            "deviceTheme": "DEVICE_THEME_SUPPORTED",
            "userInterfaceTheme": "USER_INTERFACE_THEME_DARK",
        });
        let root = self.post_innertube(ACCOUNT_MENU_URL, &payload)?;
        let info = parse_account_info(&root);
        if let Some(ref acc) = info {
            if let Err(err) = self
                .cache
                .put_json("account", &cache_key, ACCOUNT_CACHE_TTL, acc)
            {
                warn!("failed to cache account info: {err}");
            }
        }
        Ok(info)
    }

    fn list_account_channels(&self) -> Result<Vec<AccountChannel>, SourceError> {
        if !self.is_authenticated() {
            return Ok(Vec::new());
        }
        let cache_key = format!("channels:{}", self.auth_epoch.load(Ordering::Relaxed));
        if let Some(cached) = self
            .cache
            .get_json::<Vec<AccountChannel>>("account", &cache_key)
        {
            return Ok(cached);
        }
        let payload = json!({
            "context": self.innertube_context(),
            "accountReadMask": {
                "returnOwner": true,
                "returnBrandAccounts": true,
            }
        });
        let root = self.post_innertube(ACCOUNTS_LIST_URL, &payload)?;
        let channels = parse_account_channels(&root);
        if !channels.is_empty() {
            if let Err(err) =
                self.cache
                    .put_json("account", &cache_key, ACCOUNT_CACHE_TTL, &channels)
            {
                warn!("failed to cache account channels: {err}");
            }
        }
        Ok(channels)
    }

    fn get_uploaded_songs(&self) -> Result<Vec<TrackSummary>, SourceError> {
        self.require_auth()?;
        let cache_key = format!("uploads:{}", self.auth_epoch.load(Ordering::Relaxed));
        if let Some(cached) = self
            .cache
            .get_json::<Vec<TrackSummary>>("library", &cache_key)
        {
            return Ok(cached);
        }
        let payload = json!({
            "context": self.innertube_context(),
            "browseId": "FEmusic_library_privately_owned_tracks",
        });
        let root = self.post_innertube(BROWSE_URL, &payload)?;
        let mut raw_items = Vec::new();
        walk_list_items(&root, &mut raw_items);
        let mut tracks = Vec::new();
        let mut dummy_albums = Vec::new();
        let mut dummy_artists = Vec::new();
        for item in raw_items {
            classify_list_item(item, &mut tracks, &mut dummy_albums, &mut dummy_artists);
        }
        if let Err(err) = self
            .cache
            .put_json("library", &cache_key, LIBRARY_CACHE_TTL, &tracks)
        {
            warn!("failed to cache uploaded songs: {err}");
        }
        Ok(tracks)
    }

    fn get_library_playlists(&self) -> Result<Vec<PlaylistSummary>, SourceError> {
        self.require_auth()?;
        let cache_key = format!("playlists:{}", self.auth_epoch.load(Ordering::Relaxed));
        if let Some(cached) = self
            .cache
            .get_json::<Vec<PlaylistSummary>>("library", &cache_key)
        {
            debug!("library playlists cache hit");
            return Ok(cached);
        }

        let payload = json!({
            "context": self.innertube_context(),
            "browseId": "FEmusic_liked_playlists",
        });
        let root = self.post_innertube(BROWSE_URL, &payload)?;
        let playlists = parse_library_playlists(&root);
        if let Err(err) = self
            .cache
            .put_json("library", &cache_key, LIBRARY_CACHE_TTL, &playlists)
        {
            warn!("failed to cache library playlists: {err}");
        }
        Ok(playlists)
    }

    fn get_library_albums(&self) -> Result<Vec<AlbumSummary>, SourceError> {
        self.require_auth()?;
        let cache_key = format!("albums:{}", self.auth_epoch.load(Ordering::Relaxed));
        if let Some(cached) = self
            .cache
            .get_json::<Vec<AlbumSummary>>("library", &cache_key)
        {
            debug!("library albums cache hit");
            return Ok(cached);
        }

        let payload = json!({
            "context": self.innertube_context(),
            "browseId": "FEmusic_liked_albums",
        });
        let root = self.post_innertube(BROWSE_URL, &payload)?;
        let albums = parse_library_albums(&root);
        if let Err(err) = self
            .cache
            .put_json("library", &cache_key, LIBRARY_CACHE_TTL, &albums)
        {
            warn!("failed to cache library albums: {err}");
        }
        Ok(albums)
    }

    fn get_library_artists(&self) -> Result<Vec<ArtistSummary>, SourceError> {
        self.require_auth()?;
        let cache_key = format!("artists:{}", self.auth_epoch.load(Ordering::Relaxed));
        if let Some(cached) = self
            .cache
            .get_json::<Vec<ArtistSummary>>("library", &cache_key)
        {
            debug!("library artists cache hit");
            return Ok(cached);
        }

        let payload = json!({
            "context": self.innertube_context(),
            "browseId": "FEmusic_library_corpus_artists",
        });
        let root = self.post_innertube(BROWSE_URL, &payload)?;
        let artists = parse_library_artists(&root);
        if let Err(err) = self
            .cache
            .put_json("library", &cache_key, LIBRARY_CACHE_TTL, &artists)
        {
            warn!("failed to cache library artists: {err}");
        }
        Ok(artists)
    }

    fn get_artist_releases(
        &self,
        browse_id: &str,
        params: &str,
        continuation: Option<&str>,
    ) -> Result<ArtistReleasesPage, SourceError> {
        let cont_clean = continuation.map(str::trim).filter(|s| !s.is_empty());
        let bid_clean = browse_id.trim();
        let params_clean = params.trim();
        let payload = if let Some(tok) = cont_clean {
            json!({
                "context": self.innertube_context(),
                "continuation": tok,
            })
        } else {
            if bid_clean.is_empty() {
                return Err(SourceError::InvalidInput(
                    "artist releases browse_id cannot be empty".to_string(),
                ));
            }
            let mut p = json!({
                "context": self.innertube_context(),
                "browseId": bid_clean,
            });
            if !params_clean.is_empty() {
                if let Some(obj) = p.as_object_mut() {
                    obj.insert(
                        "params".to_string(),
                        Value::String(params_clean.to_string()),
                    );
                }
            }
            p
        };
        let root = self.post_innertube_public(BROWSE_URL, &payload)?;
        Ok(parse_artist_releases_page(&root))
    }

    fn save_playlist_to_library(&self, playlist_id: &str, save: bool) -> Result<(), SourceError> {
        self.require_auth()?;
        let clean = playlist_id.trim();
        let list_id = clean.strip_prefix("VL").unwrap_or(clean);
        if list_id.is_empty() {
            return Err(SourceError::InvalidInput(
                "playlist id cannot be empty".to_string(),
            ));
        }
        let endpoint = if save { LIKE_URL } else { REMOVELIKE_URL };
        let payload = json!({
            "context": self.innertube_context(),
            "target": {
                "playlistId": list_id,
            }
        });
        let _ = self.post_innertube(endpoint, &payload)?;
        self.bump_cache_epoch();
        Ok(())
    }

    fn set_subscription(&self, channel_id: &str, subscribe: bool) -> Result<(), SourceError> {
        self.require_auth()?;
        let clean = channel_id.trim();
        if clean.is_empty() {
            return Err(SourceError::InvalidInput(
                "channel id cannot be empty".to_string(),
            ));
        }
        let endpoint = if subscribe {
            SUBSCRIBE_URL
        } else {
            UNSUBSCRIBE_URL
        };
        let payload = json!({
            "context": self.innertube_context(),
            "channelIds": [clean],
        });
        let _ = self.post_innertube(endpoint, &payload)?;
        self.bump_cache_epoch();
        Ok(())
    }

    fn get_track_rating(&self, id: &TrackId) -> Result<Option<TrackRating>, SourceError> {
        let trimmed = id.0.trim();
        if trimmed.is_empty() {
            return Err(SourceError::InvalidInput(
                "track id cannot be empty".to_string(),
            ));
        }
        if !self.is_authenticated() {
            return Ok(None);
        }
        let payload = json!({
            "context": self.innertube_context(),
            "videoId": trimmed,
            "isAudioOnly": true,
        });
        let root = self.post_innertube(NEXT_URL, &payload)?;
        Ok(parse_track_rating(&root))
    }

    fn set_track_rating(&self, id: &TrackId, rating: TrackRating) -> Result<(), SourceError> {
        self.require_auth()?;
        let trimmed = id.0.trim();
        if trimmed.is_empty() {
            return Err(SourceError::InvalidInput(
                "track id cannot be empty".to_string(),
            ));
        }
        let endpoint = match rating {
            TrackRating::Like => LIKE_URL,
            TrackRating::Dislike => DISLIKE_URL,
            TrackRating::Indifferent => REMOVELIKE_URL,
        };
        let payload = json!({
            "context": self.innertube_context(),
            "target": {
                "videoId": trimmed,
            }
        });
        let _ = self.post_innertube(endpoint, &payload)?;
        self.bump_cache_epoch();
        Ok(())
    }

    fn create_playlist(
        &self,
        title: &str,
        video_ids: &[String],
    ) -> Result<PlaylistId, SourceError> {
        self.require_auth()?;
        let trimmed = title.trim();
        if trimmed.is_empty() {
            return Err(SourceError::InvalidInput(
                "playlist title cannot be empty".to_string(),
            ));
        }
        let mut payload = json!({
            "context": self.innertube_context(),
            "title": trimmed,
            "privacyStatus": "PRIVATE",
        });
        if !video_ids.is_empty() {
            if let Some(obj) = payload.as_object_mut() {
                obj.insert(
                    "videoIds".to_string(),
                    Value::Array(
                        video_ids
                            .iter()
                            .map(|id| Value::String(id.clone()))
                            .collect(),
                    ),
                );
            }
        }
        let root = self.post_innertube(CREATE_PLAYLIST_URL, &payload)?;
        let id = root
            .get("playlistId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                SourceError::Parse("missing `playlistId` in playlist/create response".to_string())
            })?;
        self.bump_cache_epoch();
        Ok(PlaylistId(id.to_string()))
    }

    fn edit_playlist(
        &self,
        id: &PlaylistId,
        title: &str,
        description: &str,
        privacy: Option<&str>,
    ) -> Result<(), SourceError> {
        self.require_auth()?;
        let clean = id.0.trim();
        let list_id = clean.strip_prefix("VL").unwrap_or(clean);
        if list_id.is_empty() {
            return Err(SourceError::InvalidInput(
                "playlist id cannot be empty".to_string(),
            ));
        }
        let mut actions = vec![
            json!({
                "action": "ACTION_SET_PLAYLIST_NAME",
                "playlistName": title.trim(),
            }),
            json!({
                "action": "ACTION_SET_PLAYLIST_DESCRIPTION",
                "playlistDescription": description,
            }),
        ];
        if let Some(priv_status) = privacy.map(str::trim).filter(|s| !s.is_empty()) {
            actions.push(json!({
                "action": "ACTION_SET_PLAYLIST_PRIVACY",
                "playlistPrivacy": priv_status,
            }));
        }
        let payload = json!({
            "context": self.innertube_context(),
            "playlistId": list_id,
            "actions": actions,
        });
        let _ = self.post_innertube(EDIT_PLAYLIST_URL, &payload)?;
        self.bump_cache_epoch();
        Ok(())
    }

    fn delete_playlist(&self, id: &PlaylistId) -> Result<(), SourceError> {
        self.require_auth()?;
        let clean = id.0.trim();
        let list_id = clean.strip_prefix("VL").unwrap_or(clean);
        if list_id.is_empty() {
            return Err(SourceError::InvalidInput(
                "playlist id cannot be empty".to_string(),
            ));
        }
        let payload = json!({
            "context": self.innertube_context(),
            "playlistId": list_id,
        });
        let _ = self.post_innertube(DELETE_PLAYLIST_URL, &payload)?;
        self.bump_cache_epoch();
        Ok(())
    }

    fn add_playlist_items(
        &self,
        id: &PlaylistId,
        video_ids: &[String],
        check_duplicates: bool,
    ) -> Result<(), SourceError> {
        self.require_auth()?;
        let clean = id.0.trim();
        let list_id = clean.strip_prefix("VL").unwrap_or(clean);
        if list_id.is_empty() || video_ids.is_empty() {
            return Err(SourceError::InvalidInput(
                "playlist id and video_ids cannot be empty".to_string(),
            ));
        }
        let dedupe = if check_duplicates {
            "DEDUPE_OPTION_CHECK"
        } else {
            "DEDUPE_OPTION_SKIP"
        };
        let actions: Vec<Value> = video_ids
            .iter()
            .map(|vid| {
                json!({
                    "action": "ACTION_ADD_VIDEO",
                    "addedVideoId": vid,
                    "dedupeOption": dedupe,
                })
            })
            .collect();
        let payload = json!({
            "context": self.innertube_context(),
            "playlistId": list_id,
            "actions": actions,
        });
        let _ = self.post_innertube(EDIT_PLAYLIST_URL, &payload)?;
        self.bump_cache_epoch();
        Ok(())
    }

    fn remove_playlist_items(
        &self,
        id: &PlaylistId,
        items: &[(String, String)],
    ) -> Result<(), SourceError> {
        self.require_auth()?;
        let clean = id.0.trim();
        let list_id = clean.strip_prefix("VL").unwrap_or(clean);
        if list_id.is_empty() || items.is_empty() {
            return Err(SourceError::InvalidInput(
                "playlist id and items cannot be empty".to_string(),
            ));
        }
        let actions: Vec<Value> = items
            .iter()
            .map(|(video_id, set_video_id)| {
                json!({
                    "action": "ACTION_REMOVE_VIDEO",
                    "removedVideoId": video_id,
                    "setVideoId": set_video_id,
                })
            })
            .collect();
        let payload = json!({
            "context": self.innertube_context(),
            "playlistId": list_id,
            "actions": actions,
        });
        let _ = self.post_innertube(EDIT_PLAYLIST_URL, &payload)?;
        self.bump_cache_epoch();
        Ok(())
    }

    fn move_playlist_item(
        &self,
        id: &PlaylistId,
        set_video_id: &str,
        successor_set_video_id: Option<&str>,
    ) -> Result<(), SourceError> {
        self.require_auth()?;
        let clean = id.0.trim();
        let list_id = clean.strip_prefix("VL").unwrap_or(clean);
        let set_id = set_video_id.trim();
        if list_id.is_empty() || set_id.is_empty() {
            return Err(SourceError::InvalidInput(
                "playlist id and set_video_id cannot be empty".to_string(),
            ));
        }
        let mut action = json!({
            "action": "ACTION_MOVE_VIDEO_BEFORE",
            "setVideoId": set_id,
        });
        if let Some(succ) = successor_set_video_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if let Some(obj) = action.as_object_mut() {
                obj.insert(
                    "movedSetVideoIdSuccessor".to_string(),
                    Value::String(succ.to_string()),
                );
            }
        }
        let payload = json!({
            "context": self.innertube_context(),
            "playlistId": list_id,
            "actions": [action],
        });
        let _ = self.post_innertube(EDIT_PLAYLIST_URL, &payload)?;
        self.bump_cache_epoch();
        Ok(())
    }

    fn get_liked_songs(&self) -> Result<PlaylistDetail, SourceError> {
        self.fetch_playlist_complete(&PlaylistId("LM".to_string()), DEFAULT_MAX_PLAYLIST_TRACKS)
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
            "context": self.innertube_context(),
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
            "context": self.innertube_context(),
            "videoId": trimmed,
        });
        let root = self.post_innertube_public(PLAYER_URL, &payload)?;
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
            "context": self.innertube_context(),
            "browseId": trimmed,
        });
        let root = self.post_innertube_public(BROWSE_URL, &payload)?;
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
        let cache_key = format!(
            "v2:{}:{}:{}",
            self.auth_scope(),
            self.auth_epoch.load(Ordering::Relaxed),
            trimmed
        );
        if let Some(cached) = self.cache.get_json::<ArtistDetail>("artists", &cache_key) {
            debug!("artist cache hit for `{trimmed}`");
            return Ok(cached);
        }

        let payload = json!({
            "context": self.innertube_context(),
            "browseId": trimmed,
        });
        let root = self.post_innertube_public(BROWSE_URL, &payload)?;
        let detail = parse_artist_detail(trimmed, &root)?;
        if let Err(err) = self
            .cache
            .put_json("artists", &cache_key, METADATA_CACHE_TTL, &detail)
        {
            warn!("failed to cache artist metadata: {err}");
        }
        Ok(detail)
    }

    fn get_playlist(&self, id: &PlaylistId) -> Result<PlaylistDetail, SourceError> {
        self.fetch_playlist_complete(id, DEFAULT_MAX_PLAYLIST_TRACKS)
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
            "context": self.innertube_context(),
            "videoId": trimmed,
            "playlistId": playlist_id,
            "enablePersistentPlaylistPanel": true,
            "isAudioOnly": true,
        });
        let root = self.post_innertube_public(NEXT_URL, &payload)?;
        let mut tracks = parse_radio_tracks(&root);
        if tracks.is_empty() || (tracks.len() == 1 && tracks[0].id.0 == trimmed) {
            let mix_payload = json!({
                "context": self.innertube_context(),
                "videoId": trimmed,
                "playlistId": format!("RD{trimmed}"),
                "enablePersistentPlaylistPanel": true,
                "isAudioOnly": true,
            });
            if let Ok(mix_root) = self.post_innertube_public(NEXT_URL, &mix_payload) {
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
            "context": self.innertube_context(),
            "target": {
                "videoId": trimmed,
            }
        });
        let _ = self.post_innertube(endpoint, &payload)?;
        self.bump_cache_epoch();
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
            "context": self.innertube_context(),
            "videoId": trimmed,
            "isAudioOnly": true,
        });
        let next_root = self.post_innertube_public(NEXT_URL, &next_payload)?;
        let Some(browse_id) = find_lyrics_browse_id(&next_root) else {
            let _ = self
                .cache
                .put_json("lyrics", trimmed, METADATA_CACHE_TTL, &None::<String>);
            return Ok(None);
        };

        let browse_payload = json!({
            "context": self.innertube_context(),
            "browseId": browse_id,
        });
        let browse_root = self.post_innertube_public(BROWSE_URL, &browse_payload)?;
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

        let cache_key = format!("v2:{}:{trimmed}", self.auth_scope());
        if let Some(cached) = self
            .cache
            .get_json::<Option<TrackCounterpart>>("counterparts", &cache_key)
        {
            debug!("counterpart cache hit for `{trimmed}`");
            return Ok(cached);
        }

        let playlist_id = format!("RDAMVM{trimmed}");
        let next_payload = json!({
            "context": self.innertube_context(),
            "videoId": trimmed,
            "playlistId": playlist_id,
            "enablePersistentPlaylistPanel": true,
            "isAudioOnly": true,
        });
        let next_root = self.post_innertube_public(NEXT_URL, &next_payload)?;
        let mut result = parse_counterpart_from_next(trimmed, &next_root);

        if result.is_none() {
            if let Some(raw_title) = title.map(str::trim).filter(|t| !t.is_empty()) {
                let clean_title = strip_title_brackets(raw_title);
                let query_title = if clean_title.is_empty() {
                    raw_title
                } else {
                    clean_title.as_str()
                };
                let query = match artist.map(str::trim).filter(|a| !a.is_empty()) {
                    Some(a) => format!("{query_title} {a}"),
                    None => query_title.to_string(),
                };
                let search_payload = json!({
                    "context": self.innertube_context(),
                    "query": query,
                    "params": VIDEO_SEARCH_PARAMS,
                });
                let search_root = self.post_innertube_public(SEARCH_URL, &search_payload)?;
                let parsed_candidates = parse_search_results(&search_root);
                let mut seen_ids = HashSet::new();
                let mut candidates = Vec::with_capacity(
                    parsed_candidates.videos.len() + parsed_candidates.tracks.len(),
                );
                for cand in parsed_candidates
                    .videos
                    .into_iter()
                    .chain(parsed_candidates.tracks)
                {
                    let cid = cand.id.0.trim().to_string();
                    if !cid.is_empty() && seen_ids.insert(cid) {
                        candidates.push(cand);
                    }
                }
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
        if let Some(ref cp) = result {
            if let (Some(audio_id), Some(video_id)) =
                (cp.audio_id.as_deref(), cp.video_id.as_deref())
            {
                let other_id = if audio_id == trimmed && video_id != trimmed {
                    Some(video_id)
                } else if video_id == trimmed && audio_id != trimmed {
                    Some(audio_id)
                } else {
                    None
                };
                if let Some(other) = other_id.filter(|id| !id.trim().is_empty()) {
                    let rev_key = format!("v2:{}:{other}", self.auth_scope());
                    let rev_val = Some(TrackCounterpart {
                        source_id: other.to_string(),
                        video_id: cp.video_id.clone(),
                        audio_id: cp.audio_id.clone(),
                        via: cp.via.clone(),
                    });
                    if let Err(err) = self.cache.put_json(
                        "counterparts",
                        &rev_key,
                        COUNTERPART_CACHE_TTL,
                        &rev_val,
                    ) {
                        warn!("failed to cache reverse track counterpart: {err}");
                    }
                }
            }
        }
        Ok(result)
    }

    fn get_comments(&self, id: &TrackId) -> Result<Value, SourceError> {
        let trimmed = id.0.trim();
        if trimmed.is_empty() {
            return Err(SourceError::InvalidInput(
                "track id cannot be empty".to_string(),
            ));
        }
        let next_root = self.post_youtube_web("next", &json!({ "videoId": trimmed }))?;
        let Some(token) = find_comments_continuation_token(&next_root) else {
            return Ok(json!({ "commentsOff": true }));
        };
        self.get_comments_page(&token)
    }

    fn get_comments_page(&self, token: &str) -> Result<Value, SourceError> {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            return Err(SourceError::InvalidInput(
                "comments token cannot be empty".to_string(),
            ));
        }
        self.post_youtube_web("next", &json!({ "continuation": trimmed }))
    }

    fn perform_comment_action(&self, endpoint: &str, body: &Value) -> Result<Value, SourceError> {
        self.require_auth()?;
        let clean = endpoint.trim().trim_start_matches('/');
        if !clean.starts_with("comment/") {
            return Err(SourceError::InvalidInput(format!(
                "unsupported comment endpoint: {clean}"
            )));
        }
        self.post_youtube_web(clean, body)
    }

    fn get_track_credits(&self, id: &TrackId) -> Result<Vec<TrackCredit>, SourceError> {
        let trimmed = id.0.trim();
        if trimmed.is_empty() {
            return Err(SourceError::InvalidInput(
                "track id cannot be empty".to_string(),
            ));
        }
        let (hl, gl) = self.locale();
        let cache_key = format!("v1:{}:{hl}:{gl}:{trimmed}", self.auth_scope());
        if let Some(cached) = self
            .cache
            .get_json::<Vec<TrackCredit>>("credits", &cache_key)
        {
            return Ok(cached);
        }

        let payload = json!({
            "context": self.innertube_context(),
            "videoId": trimmed,
        });
        let root = self.post_innertube_public(PLAYER_URL, &payload)?;
        let desc = root
            .pointer("/videoDetails/shortDescription")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let mut credits = parse_credits_from_description(desc);
        if credits.is_empty() {
            if let Some(author) = root
                .pointer("/videoDetails/author")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|a| !a.is_empty())
            {
                credits.push(TrackCredit {
                    role: "Channel".to_string(),
                    names: vec![author.to_string()],
                });
            }
        }
        if let Err(err) = self
            .cache
            .put_json("credits", &cache_key, METADATA_CACHE_TTL, &credits)
        {
            warn!("failed to cache track credits: {err}");
        }
        Ok(credits)
    }

    fn get_playlists_containing_track(&self, id: &TrackId) -> Result<HashSet<String>, SourceError> {
        let trimmed = id.0.trim();
        if trimmed.is_empty() {
            return Err(SourceError::InvalidInput(
                "track id cannot be empty".to_string(),
            ));
        }
        if !self.is_authenticated() {
            return Ok(HashSet::new());
        }
        let payload = json!({
            "context": self.innertube_context(),
            "videoIds": [trimmed],
        });
        let root = self.post_innertube(GET_ADD_TO_PLAYLIST_URL, &payload)?;
        Ok(parse_playlists_containing_track(&root))
    }
}

fn find_first_token_in_value(val: &Value) -> Option<String> {
    match val {
        Value::Object(map) => {
            if let Some(tok) = map
                .get("continuationCommand")
                .and_then(|c| c.get("token"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                return Some(tok.to_string());
            }
            if let Some(tok) = map
                .get("nextContinuationData")
                .and_then(|d| d.get("continuation"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                return Some(tok.to_string());
            }
            for child in map.values() {
                if let Some(tok) = find_first_token_in_value(child) {
                    return Some(tok);
                }
            }
            None
        }
        Value::Array(arr) => arr.iter().find_map(find_first_token_in_value),
        _ => None,
    }
}

fn find_comments_continuation_token(root: &Value) -> Option<String> {
    let panels = root.get("engagementPanels").and_then(Value::as_array)?;
    for panel in panels {
        let Some(renderer) = panel.get("engagementPanelSectionListRenderer") else {
            continue;
        };
        let target_id = renderer
            .get("targetId")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let panel_id = renderer
            .get("panelIdentifier")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if target_id.contains("comments") || panel_id.contains("comment") {
            if let Some(tok) = find_first_token_in_value(renderer) {
                return Some(tok);
            }
        }
    }
    None
}

/// Extracts structured role credits (e.g. `Producer: ...`, `Composer: ...`) from YouTube Music track descriptions.
pub fn parse_credits_from_description(desc: &str) -> Vec<TrackCredit> {
    let mut out: Vec<TrackCredit> = Vec::new();
    let push_role = |out: &mut Vec<TrackCredit>, role: &str, name: &str| {
        let r = role.trim();
        let n = name.trim();
        if r.is_empty() || n.is_empty() {
            return;
        }
        if let Some(existing) = out.iter_mut().find(|c| c.role.eq_ignore_ascii_case(r)) {
            if !existing.names.iter().any(|x| x == n) {
                existing.names.push(n.to_string());
            }
        } else {
            out.push(TrackCredit {
                role: r.to_string(),
                names: vec![n.to_string()],
            });
        }
    };

    for raw_line in desc.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.eq_ignore_ascii_case("Auto-generated by YouTube.") {
            continue;
        }
        if let Some(provider) = line.strip_prefix("Provided to YouTube by ") {
            push_role(&mut out, "Provided by", provider);
            continue;
        }
        if line.starts_with('℗') || line.starts_with('©') {
            push_role(&mut out, "Copyright", line);
            continue;
        }
        let Some((left, right)) = line.split_once(':') else {
            continue;
        };
        let role = left.trim();
        let value = right.trim();
        if role.is_empty()
            || value.is_empty()
            || role.len() > 48
            || role.starts_with("http")
            || value.starts_with("//")
            || role.chars().any(char::is_control)
        {
            continue;
        }
        push_role(&mut out, role, value);
    }

    out
}

fn parse_playlists_containing_track(val: &Value) -> HashSet<String> {
    fn walk(v: &Value, out: &mut HashSet<String>) {
        match v {
            Value::Object(map) => {
                if let Some(opt) = map.get("playlistAddToOptionRenderer") {
                    let status = opt
                        .get("containsSelectedVideos")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    if status == "ALL" {
                        if let Some(pid) = opt
                            .get("playlistId")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            out.insert(pid.to_string());
                        }
                    }
                }
                for child in map.values() {
                    walk(child, out);
                }
            }
            Value::Array(arr) => {
                for item in arr {
                    walk(item, out);
                }
            }
            _ => {}
        }
    }

    let mut out = HashSet::new();
    walk(val, &mut out);
    out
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

        let title_sufficient = if !source_tokens.is_empty() {
            title_overlap * 2 >= source_tokens.len() || title_substring
        } else {
            title_substring
        };
        if !title_sufficient {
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
            let artist_compact: String = artist_tokens.concat();
            let cand_compact: String = cand_artist_tokens.concat();
            let compact_match =
                !artist_compact.is_empty() && cand_compact.contains(&artist_compact);
            if artist_overlap > 0 || compact_match {
                score += 35;
            } else {
                score -= 80;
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
            (
                &[
                    "dance practice",
                    "visualizer",
                    "behind the scenes",
                    "making of",
                    "teaser",
                    "trailer",
                    "fancam",
                    "concert",
                    "1 hour",
                    "hour version",
                ],
                -35,
            ),
            (&["live"], -25),
            (&["remix"], -25),
            (&["acoustic", "piano"], -25),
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

        if score >= 55 {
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

fn find_browse_id_with_prefix(val: &Value, prefix: &str) -> Option<String> {
    match val {
        Value::Object(map) => {
            if let Some(browse_id) = map.get("browseId").and_then(Value::as_str) {
                if browse_id.starts_with(prefix) {
                    return Some(browse_id.to_string());
                }
            }
            for child in map.values() {
                if let Some(found) = find_browse_id_with_prefix(child, prefix) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(items) => items
            .iter()
            .find_map(|item| find_browse_id_with_prefix(item, prefix)),
        _ => None,
    }
}

fn find_lyrics_browse_id(val: &Value) -> Option<String> {
    find_browse_id_with_prefix(val, "MPLYt")
}

fn find_related_browse_id(val: &Value) -> Option<String> {
    find_browse_id_with_prefix(val, "MPTR")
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

fn is_logged_out_response(root: &Value) -> bool {
    root.pointer("/responseContext/mainAppWebResponseContext/loggedOut")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn check_response_safety(status: u16, body: &str) -> Result<(), SourceError> {
    if status == 429 {
        return Err(SourceError::RateLimited);
    }
    if status == 401 {
        return Err(SourceError::AuthRequired);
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
    id.starts_with("UC")
        || id.starts_with("MPLAUC")
        || id.starts_with("FEmusic_library_privately_owned_artist_detail")
}

fn is_playlist_browse_id(id: &str) -> bool {
    id.starts_with("VL")
        || id.starts_with("PL")
        || id.starts_with("RDCLAK")
        || id == "FEmusic_liked_videos"
        || id == "LM"
}

fn browse_page_type(nav: &Value) -> Option<&str> {
    nav.pointer(
        "/browseEndpoint/browseEndpointContextSupportedConfigs/browseEndpointContextMusicConfig/pageType",
    )
    .and_then(Value::as_str)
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
    classify_list_item_full(item, None, tracks, albums, artists, None);
}

fn classify_list_item_full(
    item: &Value,
    inherited_artist: Option<&ArtistRef>,
    tracks: &mut Vec<TrackSummary>,
    albums: &mut Vec<AlbumSummary>,
    artists: &mut Vec<ArtistSummary>,
    mut playlists: Option<&mut Vec<PlaylistSummary>>,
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

    let Some(nav) = item.get("navigationEndpoint") else {
        return;
    };
    let browse_id = nav
        .get("browseEndpoint")
        .and_then(|b| b.get("browseId"))
        .and_then(Value::as_str);

    let Some(browse_id) = browse_id else {
        return;
    };
    let page_type = browse_page_type(nav);

    if browse_id.starts_with("MPREb_") || page_type == Some("MUSIC_PAGE_TYPE_ALBUM") {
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
    } else if is_artist_browse_id(browse_id) || page_type == Some("MUSIC_PAGE_TYPE_ARTIST") {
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
    } else if is_playlist_browse_id(browse_id) || page_type == Some("MUSIC_PAGE_TYPE_PLAYLIST") {
        if let Some(ref mut dst) = playlists {
            let subtitle = parse_flex_column_runs(item, 1)
                .map(|runs| {
                    runs.iter()
                        .filter_map(|r| r.get("text").and_then(Value::as_str))
                        .collect::<String>()
                        .trim()
                        .to_string()
                })
                .filter(|s| !s.is_empty());
            dst.push(PlaylistSummary {
                id: PlaylistId(browse_id.to_string()),
                title,
                subtitle,
                thumbnails,
            });
        }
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

fn push_card_shelf_top_result(card: &Value, out: &mut SearchResults) {
    let Some(title_runs) = card
        .get("title")
        .and_then(|t| t.get("runs"))
        .and_then(Value::as_array)
    else {
        return;
    };
    let name: String = title_runs
        .iter()
        .filter_map(|r| r.get("text").and_then(Value::as_str))
        .collect::<String>()
        .trim()
        .to_string();
    if name.is_empty() {
        return;
    }
    let subtitle = collect_runs_text(card.get("subtitle")).trim().to_string();
    let thumbnails = parse_thumbnails(card.get("thumbnail"));
    let browse_id = title_runs
        .iter()
        .find_map(extract_browse_id_from_run)
        .or_else(|| {
            card.get("onTap")
                .and_then(|o| o.get("browseEndpoint"))
                .and_then(|b| b.get("browseId"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        });
    let video_id = title_runs
        .iter()
        .find_map(|r| {
            r.get("navigationEndpoint")
                .and_then(|n| n.get("watchEndpoint"))
                .and_then(|w| w.get("videoId"))
                .and_then(Value::as_str)
        })
        .or_else(|| {
            card.get("onTap")
                .and_then(|o| o.get("watchEndpoint"))
                .and_then(|w| w.get("videoId"))
                .and_then(Value::as_str)
        })
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    if let Some(bid) = browse_id {
        if is_artist_browse_id(&bid) {
            if !out.artists.iter().any(|a| a.id.0 == bid) {
                out.artists.push(ArtistSummary {
                    id: ArtistId(bid),
                    name,
                    subscribers: (!subtitle.is_empty()).then_some(subtitle),
                    thumbnails,
                });
            }
            return;
        }
        if bid.starts_with("MPREb_") || bid.starts_with("OLAK5uy_") {
            if !out.albums.iter().any(|a| a.id.0 == bid) {
                out.albums.push(AlbumSummary {
                    id: AlbumId(bid),
                    title: name,
                    artists: if subtitle.is_empty() {
                        Vec::new()
                    } else {
                        vec![subtitle]
                    },
                    year: None,
                    thumbnails,
                });
            }
            return;
        }
        if bid.starts_with("VL") || bid.starts_with("PL") || bid.starts_with("RD") {
            if !out.playlists.iter().any(|p| p.id.0 == bid) {
                out.playlists.push(PlaylistSummary {
                    id: PlaylistId(bid),
                    title: name,
                    subtitle: (!subtitle.is_empty()).then_some(subtitle),
                    thumbnails,
                });
            }
            return;
        }
    }

    if let Some(vid) = video_id {
        if !out.tracks.iter().any(|t| t.id.0 == vid) {
            out.tracks.push(TrackSummary {
                id: TrackId(vid),
                title: name,
                artists: if subtitle.is_empty() {
                    Vec::new()
                } else {
                    vec![subtitle]
                },
                artist_refs: Vec::new(),
                album: None,
                duration_secs: None,
                thumbnails,
            });
        }
    }
}

fn extract_shelf_continuation_token(shelf: &Value) -> Option<String> {
    if let Some(tok) = shelf
        .get("continuations")
        .and_then(Value::as_array)
        .and_then(|arr| {
            arr.iter().find_map(|c| {
                c.get("nextContinuationData")
                    .and_then(|d| d.get("continuation"))
                    .and_then(Value::as_str)
            })
        })
    {
        if !tok.is_empty() {
            return Some(tok.to_string());
        }
    }
    shelf
        .get("bottomEndpoint")
        .and_then(|e| e.get("searchEndpoint"))
        .and_then(|s| s.get("params"))
        .and_then(Value::as_str)
        .filter(|p| !p.is_empty())
        .map(|p| format!("params:{p}"))
}

fn walk_search_tree(
    val: &Value,
    in_video_shelf: bool,
    inherited_artist: Option<ArtistRef>,
    out: &mut SearchResults,
) {
    match val {
        Value::Object(map) => {
            if let Some(shelf) = map.get("musicShelfRenderer") {
                let shelf_title = collect_runs_text(shelf.get("title"))
                    .trim()
                    .to_ascii_lowercase();
                let is_video = shelf_title == "videos"
                    || shelf_title == "video"
                    || shelf_title.starts_with("video")
                    || shelf_title.contains("video");
                let token = extract_shelf_continuation_token(shelf);
                if is_video {
                    if out.videos_continuation.is_none() {
                        out.videos_continuation = token;
                    }
                } else if (out.tracks_continuation.is_none()
                    || out
                        .tracks_continuation
                        .as_deref()
                        .is_some_and(|t| t.starts_with("params:")))
                    && (shelf_title == "songs"
                        || shelf_title == "song"
                        || shelf_title == "top songs"
                        || token.as_deref().is_some_and(|t| !t.starts_with("params:")))
                {
                    if let Some(t) = token {
                        out.tracks_continuation = Some(t);
                    }
                }
                if let Some(contents) = shelf.get("contents") {
                    walk_search_tree(contents, is_video, inherited_artist.clone(), out);
                }
                return;
            }
            if let Some(card) = map.get("musicCardShelfRenderer") {
                push_card_shelf_top_result(card, out);
                let card_artist = extract_card_shelf_artist(card).or(inherited_artist.clone());
                if let Some(contents) = card.get("contents") {
                    walk_search_tree(contents, false, card_artist, out);
                }
                for (k, child) in map {
                    if k != "musicCardShelfRenderer" {
                        walk_search_tree(child, in_video_shelf, inherited_artist.clone(), out);
                    }
                }
                return;
            }
            if let Some(item) = map.get("musicResponsiveListItemRenderer") {
                let dst = if in_video_shelf {
                    &mut out.videos
                } else {
                    &mut out.tracks
                };
                classify_list_item_full(
                    item,
                    inherited_artist.as_ref(),
                    dst,
                    &mut out.albums,
                    &mut out.artists,
                    Some(&mut out.playlists),
                );
            }
            for child in map.values() {
                walk_search_tree(child, in_video_shelf, inherited_artist.clone(), out);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                walk_search_tree(child, in_video_shelf, inherited_artist.clone(), out);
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

struct RawShelf<'a> {
    title: String,
    strapline: Option<String>,
    strap_thumb: Option<String>,
    is_list_shelf: bool,
    node: &'a Value,
}

fn walk_shelves<'a>(val: &'a Value, out: &mut Vec<RawShelf<'a>>) {
    match val {
        Value::Object(map) => {
            if let Some(carousel) = map
                .get("musicCarouselShelfRenderer")
                .or_else(|| map.get("musicImmersiveCarouselShelfRenderer"))
            {
                let header = carousel
                    .get("header")
                    .and_then(|h| h.get("musicCarouselShelfBasicHeaderRenderer"));
                let title = collect_runs_text(header.and_then(|b| b.get("title")));
                let strapline = header
                    .map(|b| collect_runs_text(b.get("strapline")))
                    .filter(|s| !s.is_empty());
                let strap_thumb = header
                    .and_then(|b| b.get("thumbnail"))
                    .map(|t| parse_thumbnails(Some(t)))
                    .and_then(|thumbs| {
                        crate::model::select_thumbnail(&thumbs, 120)
                            .or_else(|| thumbs.last())
                            .map(|t| t.url.clone())
                    });
                out.push(RawShelf {
                    title,
                    strapline,
                    strap_thumb,
                    is_list_shelf: false,
                    node: carousel,
                });
                return;
            }
            if let Some(shelf) = map.get("musicShelfRenderer") {
                let title = collect_runs_text(shelf.get("title"));
                let strapline =
                    Some(collect_runs_text(shelf.get("strapline"))).filter(|s| !s.is_empty());
                out.push(RawShelf {
                    title,
                    strapline,
                    strap_thumb: None,
                    is_list_shelf: true,
                    node: shelf,
                });
                return;
            }
            if let Some(grid) = map.get("gridRenderer") {
                let title = collect_runs_text(
                    grid.get("header")
                        .and_then(|h| h.get("gridHeaderRenderer"))
                        .and_then(|g| g.get("title")),
                );
                out.push(RawShelf {
                    title,
                    strapline: None,
                    strap_thumb: None,
                    is_list_shelf: false,
                    node: grid,
                });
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
    artists: &mut Vec<ArtistSummary>,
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
        let artists_vec = subtitle
            .as_deref()
            .map(|s| vec![s.to_string()])
            .unwrap_or_default();
        let duration_secs = extract_two_row_card_duration(card.get("subtitle"));
        tracks.push(TrackSummary {
            id: TrackId(video_id.to_string()),
            title,
            artists: artists_vec,
            artist_refs: Vec::new(),
            album: None,
            duration_secs,
            thumbnails,
        });
        return;
    }

    if let Some(nav) = card.get("navigationEndpoint") {
        if let Some(browse_id) = nav
            .get("browseEndpoint")
            .and_then(|b| b.get("browseId"))
            .and_then(Value::as_str)
        {
            let page_type = browse_page_type(nav);
            if browse_id.starts_with("MPREb_") || page_type == Some("MUSIC_PAGE_TYPE_ALBUM") {
                let artists_vec = subtitle
                    .as_deref()
                    .map(|s| vec![s.to_string()])
                    .unwrap_or_default();
                albums.push(AlbumSummary {
                    id: AlbumId(browse_id.to_string()),
                    title,
                    artists: artists_vec,
                    year: None,
                    thumbnails,
                });
            } else if is_artist_browse_id(browse_id) || page_type == Some("MUSIC_PAGE_TYPE_ARTIST")
            {
                artists.push(ArtistSummary {
                    id: ArtistId(browse_id.to_string()),
                    name: title,
                    subscribers: subtitle,
                    thumbnails,
                });
            } else if is_playlist_browse_id(browse_id)
                || page_type == Some("MUSIC_PAGE_TYPE_PLAYLIST")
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
}

fn extract_home_chips(val: &Value, out: &mut Vec<FeedChip>) {
    match val {
        Value::Object(map) => {
            if let Some(cloud) = map.get("chipCloudRenderer") {
                if let Some(chips) = cloud.get("chips").and_then(Value::as_array) {
                    for entry in chips {
                        let Some(chip) = entry.get("chipCloudChipRenderer") else {
                            continue;
                        };
                        let title = collect_runs_text(chip.get("text"));
                        if title.is_empty() {
                            continue;
                        }
                        let selected = chip
                            .get("isSelected")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        let params = chip
                            .get("navigationEndpoint")
                            .and_then(|n| n.get("browseEndpoint"))
                            .and_then(|b| b.get("params"))
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        out.push(FeedChip {
                            title,
                            params,
                            selected,
                        });
                    }
                }
                return;
            }
            for child in map.values() {
                extract_home_chips(child, out);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                extract_home_chips(child, out);
            }
        }
        _ => {}
    }
}

fn extract_section_list_continuation(val: &Value) -> Option<String> {
    match val {
        Value::Object(map) => {
            if let Some(cont_item) = map.get("continuationItemRenderer") {
                if let Some(tok) = cont_item
                    .get("continuationEndpoint")
                    .and_then(|e| e.get("continuationCommand"))
                    .and_then(|c| c.get("token"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    return Some(tok.to_string());
                }
            }
            for key in ["sectionListContinuation", "sectionListRenderer"] {
                if let Some(sec) = map.get(key) {
                    if let Some(tok) =
                        sec.get("continuations")
                            .and_then(Value::as_array)
                            .and_then(|arr| {
                                arr.iter().find_map(|c| {
                                    c.get("nextContinuationData")
                                        .or_else(|| c.get("nextRadioContinuationData"))
                                        .and_then(|d| d.get("continuation"))
                                        .and_then(Value::as_str)
                                })
                            })
                    {
                        if !tok.is_empty() {
                            return Some(tok.to_string());
                        }
                    }
                    if let Some(tok) = sec
                        .get("contents")
                        .and_then(Value::as_array)
                        .and_then(|arr| arr.iter().find_map(extract_section_list_continuation))
                    {
                        return Some(tok);
                    }
                }
            }
            if let Some(actions) = map
                .get("onResponseReceivedActions")
                .and_then(Value::as_array)
            {
                if let Some(tok) = actions.iter().find_map(extract_section_list_continuation) {
                    return Some(tok);
                }
            }
            for child in map.values() {
                if let Some(found) = extract_section_list_continuation(child) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => arr.iter().find_map(extract_section_list_continuation),
        _ => None,
    }
}

fn percent_encode_query_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(*byte, b'-' | b'_' | b'.' | b'~') {
            out.push(*byte as char);
        } else {
            out.push('%');
            out.push_str(&format!("{byte:02X}"));
        }
    }
    out
}

fn parse_home_feed(root: &Value) -> HomeFeed {
    let mut chips = Vec::new();
    extract_home_chips(root, &mut chips);
    let continuation = extract_section_list_continuation(root);

    let mut raw_shelves = Vec::new();
    walk_shelves(root, &mut raw_shelves);

    let mut sections = Vec::new();
    for raw in raw_shelves {
        let mut tracks = Vec::new();
        let mut albums = Vec::new();
        let mut playlists = Vec::new();
        let mut artists = Vec::new();

        let mut list_items = Vec::new();
        walk_list_items(raw.node, &mut list_items);
        for item in list_items {
            classify_list_item_full(
                item,
                None,
                &mut tracks,
                &mut albums,
                &mut artists,
                Some(&mut playlists),
            );
        }

        let mut two_row_items = Vec::new();
        walk_two_row_items(raw.node, &mut two_row_items);
        for card in two_row_items {
            classify_two_row_card(card, &mut tracks, &mut albums, &mut playlists, &mut artists);
        }

        if !tracks.is_empty() || !albums.is_empty() || !playlists.is_empty() || !artists.is_empty()
        {
            sections.push(HomeSection {
                title: if raw.title.is_empty() {
                    "Đề xuất".to_string()
                } else {
                    raw.title
                },
                tracks,
                albums,
                playlists,
                artists,
                strapline: raw.strapline,
                strap_thumb: raw.strap_thumb,
            });
        }
    }

    HomeFeed {
        chips,
        sections,
        continuation,
        from_cache: false,
    }
}

fn parse_mood_groups(root: &Value) -> Vec<MoodGroup> {
    let mut raw_shelves = Vec::new();
    walk_shelves(root, &mut raw_shelves);

    let mut groups = Vec::new();
    for raw in raw_shelves {
        let mut btns = Vec::new();
        fn walk_nav_buttons<'a>(val: &'a Value, out: &mut Vec<&'a Value>) {
            match val {
                Value::Object(map) => {
                    if let Some(btn) = map.get("musicNavigationButtonRenderer") {
                        out.push(btn);
                    }
                    for child in map.values() {
                        walk_nav_buttons(child, out);
                    }
                }
                Value::Array(arr) => {
                    for child in arr {
                        walk_nav_buttons(child, out);
                    }
                }
                _ => {}
            }
        }
        walk_nav_buttons(raw.node, &mut btns);

        let mut moods = Vec::new();
        for btn in btns {
            let title = collect_runs_text(btn.get("buttonText"));
            let Some(params) = btn
                .pointer("/clickCommand/browseEndpoint/params")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            if title.is_empty() {
                continue;
            }
            let color = btn
                .pointer("/solid/leftStripeColor")
                .and_then(Value::as_u64)
                .unwrap_or(0xFF60_6060) as u32;
            moods.push(MoodItem {
                title,
                params: params.to_string(),
                color,
            });
        }

        if !moods.is_empty() {
            groups.push(MoodGroup {
                title: raw.title,
                moods,
            });
        }
    }
    groups
}

fn parse_library_playlists(root: &Value) -> Vec<PlaylistSummary> {
    let mut two_row_items = Vec::new();
    walk_two_row_items(root, &mut two_row_items);

    let mut playlists = Vec::new();
    let mut dummy_tracks = Vec::new();
    let mut dummy_albums = Vec::new();
    let mut dummy_artists = Vec::new();
    for card in two_row_items {
        classify_two_row_card(
            card,
            &mut dummy_tracks,
            &mut dummy_albums,
            &mut playlists,
            &mut dummy_artists,
        );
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

fn parse_library_albums(root: &Value) -> Vec<AlbumSummary> {
    let mut albums = Vec::new();
    let mut dummy_tracks = Vec::new();
    let mut dummy_playlists = Vec::new();
    let mut dummy_artists = Vec::new();

    let mut two_row_items = Vec::new();
    walk_two_row_items(root, &mut two_row_items);
    for card in two_row_items {
        classify_two_row_card(
            card,
            &mut dummy_tracks,
            &mut albums,
            &mut dummy_playlists,
            &mut dummy_artists,
        );
    }

    if albums.is_empty() {
        let mut list_items = Vec::new();
        walk_list_items(root, &mut list_items);
        for item in list_items {
            classify_list_item(item, &mut dummy_tracks, &mut albums, &mut dummy_artists);
        }
    }
    albums
}

fn parse_library_artists(root: &Value) -> Vec<ArtistSummary> {
    let mut artists = Vec::new();
    let mut dummy_tracks = Vec::new();
    let mut dummy_albums = Vec::new();
    let mut dummy_playlists = Vec::new();

    let mut list_items = Vec::new();
    walk_list_items(root, &mut list_items);
    for item in list_items {
        classify_list_item(item, &mut dummy_tracks, &mut dummy_albums, &mut artists);
    }

    let mut seen: HashSet<String> = artists.iter().map(|a| a.id.0.clone()).collect();
    let mut two_row_artists = Vec::new();
    let mut two_row_items = Vec::new();
    walk_two_row_items(root, &mut two_row_items);
    for card in two_row_items {
        classify_two_row_card(
            card,
            &mut dummy_tracks,
            &mut dummy_albums,
            &mut dummy_playlists,
            &mut two_row_artists,
        );
    }
    for a in two_row_artists {
        if seen.insert(a.id.0.clone()) {
            artists.push(a);
        }
    }
    artists
}

fn parse_artist_releases_page(root: &Value) -> ArtistReleasesPage {
    let mut albums = Vec::new();
    let mut dummy_tracks = Vec::new();
    let mut dummy_playlists = Vec::new();
    let mut dummy_artists = Vec::new();

    let mut two_row_items = Vec::new();
    walk_two_row_items(root, &mut two_row_items);
    for card in two_row_items {
        classify_two_row_card(
            card,
            &mut dummy_tracks,
            &mut albums,
            &mut dummy_playlists,
            &mut dummy_artists,
        );
    }

    if albums.is_empty() {
        let mut list_items = Vec::new();
        walk_list_items(root, &mut list_items);
        for item in list_items {
            classify_list_item(item, &mut dummy_tracks, &mut albums, &mut dummy_artists);
        }
    }

    let continuation = extract_section_list_continuation(root).or_else(|| {
        fn find_grid_cont(val: &Value) -> Option<String> {
            match val {
                Value::Object(map) => {
                    for key in ["gridContinuation", "gridRenderer"] {
                        if let Some(tok) = map
                            .get(key)
                            .and_then(|g| g.get("continuations"))
                            .and_then(Value::as_array)
                            .and_then(|arr| {
                                arr.iter().find_map(|c| {
                                    c.get("nextContinuationData")
                                        .and_then(|d| d.get("continuation"))
                                        .and_then(Value::as_str)
                                })
                            })
                            .filter(|s| !s.is_empty())
                        {
                            return Some(tok.to_string());
                        }
                    }
                    map.values().find_map(find_grid_cont)
                }
                Value::Array(arr) => arr.iter().find_map(find_grid_cont),
                _ => None,
            }
        }
        find_grid_cont(root)
    });

    ArtistReleasesPage {
        albums,
        continuation,
    }
}

fn parse_track_rating(root: &Value) -> Option<TrackRating> {
    fn find_status(val: &Value) -> Option<&str> {
        match val {
            Value::Object(map) => {
                if let Some(status) = map.get("likeStatus").and_then(Value::as_str) {
                    return Some(status);
                }
                for child in map.values() {
                    if let Some(found) = find_status(child) {
                        return Some(found);
                    }
                }
                None
            }
            Value::Array(arr) => arr.iter().find_map(find_status),
            _ => None,
        }
    }
    match find_status(root)? {
        "LIKE" => Some(TrackRating::Like),
        "DISLIKE" => Some(TrackRating::Dislike),
        "INDIFFERENT" => Some(TrackRating::Indifferent),
        _ => None,
    }
}

fn json_has_key(val: &Value, key: &str) -> bool {
    match val {
        Value::Object(map) => {
            map.contains_key(key) || map.values().any(|child| json_has_key(child, key))
        }
        Value::Array(arr) => arr.iter().any(|child| json_has_key(child, key)),
        _ => false,
    }
}

fn find_first_object_by_key<'a>(val: &'a Value, key: &str) -> Option<&'a Value> {
    match val {
        Value::Object(map) => {
            if let Some(found) = map.get(key) {
                return Some(found);
            }
            for child in map.values() {
                if let Some(found) = find_first_object_by_key(child, key) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => arr.iter().find_map(|c| find_first_object_by_key(c, key)),
        _ => None,
    }
}

fn extract_continuation_item_token(items: &Value) -> Option<String> {
    items.as_array()?.iter().find_map(|item| {
        item.get("continuationItemRenderer")
            .and_then(|c| c.pointer("/continuationEndpoint/continuationCommand/token"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    })
}

fn extract_shelf_own_continuation(shelf: &Value) -> Option<String> {
    extract_shelf_continuation_token(shelf).or_else(|| {
        shelf
            .get("contents")
            .and_then(extract_continuation_item_token)
    })
}

fn find_playlist_tracks_container(root: &Value) -> Option<&Value> {
    if let Some(actions) = root
        .get("onResponseReceivedActions")
        .and_then(Value::as_array)
    {
        for action in actions {
            if let Some(items) = action.pointer("/appendContinuationItemsAction/continuationItems")
            {
                return Some(items);
            }
        }
    }
    if let Some(cont) = root
        .pointer("/continuationContents/musicPlaylistShelfContinuation")
        .or_else(|| root.pointer("/continuationContents/musicShelfContinuation"))
    {
        return Some(cont);
    }
    find_first_object_by_key(root, "musicPlaylistShelfRenderer")
        .or_else(|| find_first_object_by_key(root, "musicShelfRenderer"))
}

fn extract_playlist_continuation(root: &Value) -> Option<String> {
    // 1. Continuation response using `onResponseReceivedActions`.
    if let Some(actions) = root
        .get("onResponseReceivedActions")
        .and_then(Value::as_array)
    {
        for action in actions {
            if let Some(items) = action.pointer("/appendContinuationItemsAction/continuationItems")
            {
                return extract_continuation_item_token(items);
            }
        }
    }
    // 2. Continuation response using `continuationContents`.
    if let Some(cont) = root
        .pointer("/continuationContents/musicPlaylistShelfContinuation")
        .or_else(|| root.pointer("/continuationContents/musicShelfContinuation"))
    {
        return extract_shelf_own_continuation(cont);
    }
    // 3. Initial browse response: inspect ONLY the playlist tracks shelf so we never
    //    mistake an outer `sectionListRenderer` "Suggestions" continuation for more tracks.
    if let Some(shelf) = find_first_object_by_key(root, "musicPlaylistShelfRenderer") {
        return extract_shelf_own_continuation(shelf);
    }
    if let Some(shelf) = find_first_object_by_key(root, "musicShelfRenderer") {
        return extract_shelf_own_continuation(shelf);
    }
    None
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

    let owned = playlist_id != "LM"
        && playlist_id != "FEmusic_liked_videos"
        && (json_has_key(root, "musicEditablePlaylistDetailHeaderRenderer")
            || json_has_key(root, "musicPlaylistEditHeaderRenderer")
            || json_has_key(root, "playlistEditEndpoint"));

    let tracks_scope = find_playlist_tracks_container(root).unwrap_or(root);
    let mut raw_items = Vec::new();
    walk_list_items(tracks_scope, &mut raw_items);
    let mut tracks = Vec::new();
    let mut set_video_ids = Vec::new();
    let mut dummy_albums = Vec::new();
    let mut dummy_artists = Vec::new();
    for item in raw_items {
        let before = tracks.len();
        classify_list_item(item, &mut tracks, &mut dummy_albums, &mut dummy_artists);
        if tracks.len() > before {
            let set_id = item
                .get("playlistItemData")
                .and_then(|p| p.get("playlistSetVideoId"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            set_video_ids.push(set_id);
        }
    }

    let continuation = extract_playlist_continuation(root);

    PlaylistDetail {
        id: PlaylistId(playlist_id.to_string()),
        title,
        subtitle,
        thumbnails,
        tracks,
        set_video_ids,
        owned,
        continuation,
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
    let mut results = SearchResults::default();
    walk_search_tree(root, false, None, &mut results);
    results
}

fn parse_search_page(root: &Value) -> SearchPage {
    if let Some(shelf) = root.pointer("/continuationContents/musicShelfContinuation") {
        let continuation = shelf
            .get("continuations")
            .and_then(Value::as_array)
            .and_then(|arr| {
                arr.iter().find_map(|c| {
                    c.get("nextContinuationData")
                        .and_then(|d| d.get("continuation"))
                        .and_then(Value::as_str)
                })
            })
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let mut tracks = Vec::new();
        let mut dummy_albums = Vec::new();
        let mut dummy_artists = Vec::new();
        let mut list_items = Vec::new();
        walk_list_items(shelf, &mut list_items);
        for item in list_items {
            classify_list_item(item, &mut tracks, &mut dummy_albums, &mut dummy_artists);
        }
        return SearchPage {
            tracks,
            continuation,
        };
    }

    let parsed = parse_search_results(root);
    let (tracks, continuation) = if !parsed.tracks.is_empty() {
        let cont = parsed
            .tracks_continuation
            .filter(|t| !t.starts_with("params:"));
        (parsed.tracks, cont)
    } else {
        let cont = parsed
            .videos_continuation
            .filter(|t| !t.starts_with("params:"));
        (parsed.videos, cont)
    };
    SearchPage {
        tracks,
        continuation,
    }
}

fn parse_search_suggestions(root: &Value) -> SearchSuggestions {
    let mut out = SearchSuggestions::default();
    let Some(contents) = root.get("contents").and_then(Value::as_array) else {
        return out;
    };
    for section in contents {
        let Some(items) = section
            .get("searchSuggestionsSectionRenderer")
            .and_then(|s| s.get("contents"))
            .and_then(Value::as_array)
        else {
            continue;
        };
        for entry in items {
            if let Some(sug) = entry.get("searchSuggestionRenderer") {
                let text = collect_runs_text(sug.get("suggestion"));
                if !text.is_empty() {
                    out.terms.push(SearchSuggestionTerm {
                        text,
                        forget_token: None,
                    });
                }
            } else if let Some(hist) = entry.get("historySuggestionRenderer") {
                let text = collect_runs_text(hist.get("suggestion"));
                let forget_token = hist
                    .pointer("/serviceEndpoint/feedbackEndpoint/feedbackToken")
                    .or_else(|| {
                        hist.pointer(
                            "/removeHistoryButton/buttonRenderer/serviceEndpoint/feedbackEndpoint/feedbackToken",
                        )
                    })
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                if !text.is_empty() {
                    out.terms.push(SearchSuggestionTerm { text, forget_token });
                }
            } else if let Some(item) = entry.get("musicResponsiveListItemRenderer") {
                classify_list_item_full(
                    item,
                    None,
                    &mut out.tracks,
                    &mut out.albums,
                    &mut out.artists,
                    Some(&mut out.playlists),
                );
            }
        }
    }
    out
}

fn parse_account_info(root: &Value) -> Option<AccountInfo> {
    fn find_header(val: &Value) -> Option<&Value> {
        match val {
            Value::Object(map) => {
                if let Some(h) = map.get("activeAccountHeaderRenderer") {
                    return Some(h);
                }
                map.values().find_map(find_header)
            }
            Value::Array(arr) => arr.iter().find_map(find_header),
            _ => None,
        }
    }
    let header = find_header(root)?;
    let name = Some(collect_runs_text(header.get("accountName"))).filter(|s| !s.is_empty());
    let handle = Some(collect_runs_text(header.get("channelHandle"))).filter(|s| !s.is_empty());
    let thumbs = parse_thumbnails(header.get("accountPhoto"));
    let photo_url = crate::model::select_thumbnail(&thumbs, 120)
        .or_else(|| thumbs.last())
        .map(|t| t.url.clone());
    Some(AccountInfo {
        name,
        handle,
        photo_url,
    })
}

fn sanitize_scope_id(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn extract_channel_page_id(item: &Value) -> Option<String> {
    let tokens = item
        .get("serviceEndpoint")
        .and_then(|ep| ep.get("selectActiveIdentityEndpoint"))
        .and_then(|sa| sa.get("supportedTokens"))
        .and_then(Value::as_array)?;
    for token in tokens {
        if let Some(pid) = token
            .get("pageIdToken")
            .and_then(|p| p.get("pageId"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(pid.to_string());
        }
        if let Some(pid) = token
            .get("delegatedSessionId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(pid.to_string());
        }
    }
    None
}

fn parse_account_channels(root: &Value) -> Vec<AccountChannel> {
    fn walk<'a>(val: &'a Value, out: &mut Vec<&'a Value>) {
        match val {
            Value::Object(map) => {
                if let Some(item) = map.get("accountItemRenderer") {
                    out.push(item);
                } else if let Some(item) = map.get("accountItem").and_then(|v| {
                    v.get("accountItemRenderer")
                        .or_else(|| v.is_object().then_some(v))
                }) {
                    out.push(item);
                }
                for child in map.values() {
                    walk(child, out);
                }
            }
            Value::Array(arr) => {
                for child in arr {
                    walk(child, out);
                }
            }
            _ => {}
        }
    }

    let mut renderers = Vec::new();
    walk(root, &mut renderers);

    let mut channels = Vec::new();
    let mut seen_page_ids: HashSet<Option<String>> = HashSet::new();
    for item in renderers {
        let name = collect_runs_text(item.get("accountName"));
        let name = if name.is_empty() {
            collect_runs_text(item.get("title"))
        } else {
            name
        };
        if name.is_empty() {
            continue;
        }
        let handle = Some(collect_runs_text(item.get("channelHandle"))).filter(|s| !s.is_empty());
        let has_channel = item
            .get("hasChannel")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let is_selected = item
            .get("isSelected")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let page_id = extract_channel_page_id(item);
        if seen_page_ids.insert(page_id.clone()) {
            channels.push(AccountChannel {
                name,
                handle,
                has_channel,
                page_id,
                is_selected,
            });
        }
    }
    channels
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
    fn unwrap_editable(h: &Value) -> Option<&Value> {
        h.get("musicResponsiveHeaderRenderer")
            .or_else(|| h.get("musicDetailHeaderRenderer"))
            .or_else(|| h.get("musicImmersiveHeaderRenderer"))
            .or_else(|| h.get("musicVisualHeaderRenderer"))
            .or_else(|| h.get("musicHeaderRenderer"))
            .or_else(|| {
                h.get("musicEditablePlaylistDetailHeaderRenderer")
                    .and_then(|e| e.get("header"))
                    .and_then(|ih| {
                        ih.get("musicResponsiveHeaderRenderer")
                            .or_else(|| ih.get("musicDetailHeaderRenderer"))
                    })
            })
    }

    root.get("header").and_then(unwrap_editable).or_else(|| {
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
                        .or_else(|| m.get("musicVisualHeaderRenderer"))
                        .or_else(|| m.get("musicHeaderRenderer"))
                    {
                        *dst = Some(h);
                        return;
                    }
                    if let Some(edit) = m.get("musicEditablePlaylistDetailHeaderRenderer") {
                        if let Some(ih) = edit.get("header").and_then(|h| {
                            h.get("musicResponsiveHeaderRenderer")
                                .or_else(|| h.get("musicDetailHeaderRenderer"))
                        }) {
                            *dst = Some(ih);
                            return;
                        }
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

fn find_album_audio_playlist_id(val: &Value) -> Option<String> {
    match val {
        Value::Object(map) => {
            if let Some(pid) = map.get("playlistId").and_then(Value::as_str) {
                if pid.starts_with("OLAK") {
                    return Some(pid.to_string());
                }
            }
            for child in map.values() {
                if let Some(found) = find_album_audio_playlist_id(child) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => arr.iter().find_map(find_album_audio_playlist_id),
        _ => None,
    }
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
    let audio_playlist_id =
        find_album_audio_playlist_id(header).or_else(|| find_album_audio_playlist_id(root));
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
        audio_playlist_id,
    })
}

fn extract_shelf_playlist_id(node: &Value) -> Option<String> {
    const POINTERS: &[&str] = &[
        "/bottomEndpoint/browseEndpoint/browseId",
        "/moreContentButton/buttonRenderer/navigationEndpoint/browseEndpoint/browseId",
        "/title/runs/0/navigationEndpoint/browseEndpoint/browseId",
        "/header/musicCarouselShelfBasicHeaderRenderer/moreContentButton/buttonRenderer/navigationEndpoint/browseEndpoint/browseId",
        "/header/musicCarouselShelfBasicHeaderRenderer/title/runs/0/navigationEndpoint/browseEndpoint/browseId",
        "/bottomEndpoint/watchPlaylistEndpoint/playlistId",
        "/playButton/buttonRenderer/navigationEndpoint/watchPlaylistEndpoint/playlistId",
        "/title/runs/0/navigationEndpoint/watchPlaylistEndpoint/playlistId",
    ];
    for ptr in POINTERS {
        let Some(raw) = node
            .pointer(ptr)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        if raw.starts_with("MPAD") || raw.starts_with("UC") {
            continue;
        }
        if let Some(stripped) = raw.strip_prefix("VL") {
            if !stripped.is_empty() {
                return Some(stripped.to_string());
            }
            continue;
        }
        if raw.starts_with("PL")
            || raw.starts_with("OLAK")
            || raw.starts_with("RDCLAK")
            || raw.starts_with("FEmusic_")
            || raw == "LM"
        {
            return Some(raw.to_string());
        }
    }
    None
}

fn fill_track_artist(track: &mut TrackSummary, artist_ref: Option<&ArtistRef>) {
    if track.artists.is_empty() {
        if let Some(ar) = artist_ref {
            track.artists.push(ar.name.clone());
            if track.artist_refs.is_empty() {
                track.artist_refs.push(ar.clone());
            }
        }
    }
}

fn parse_artist_detail(artist_id: &str, root: &Value) -> Result<ArtistDetail, SourceError> {
    let header = find_header_renderer(root)
        .ok_or_else(|| SourceError::Parse("missing artist header renderer".to_string()))?;

    let name = collect_runs_text(header.get("title"));
    let description = Some(collect_runs_text(header.get("description"))).filter(|s| !s.is_empty());
    let thumbnails = parse_thumbnails(header.get("thumbnail"));
    let monthly_audience = header
        .get("monthlyListenerCount")
        .map(|v| collect_runs_text(Some(v)))
        .filter(|s| !s.is_empty());
    let sub_btn = header
        .get("subscriptionButton")
        .and_then(|b| b.get("subscribeButtonRenderer"));
    let subscribers = sub_btn.and_then(|s| {
        s.get("subscriberCountText")
            .map(|v| collect_runs_text(Some(v)))
            .filter(|t| !t.is_empty())
            .or_else(|| {
                s.get("shortSubscriberCountText")
                    .map(|v| collect_runs_text(Some(v)))
                    .filter(|t| !t.is_empty())
            })
            .or_else(|| {
                s.get("longSubscriberCountText")
                    .map(|v| collect_runs_text(Some(v)))
                    .filter(|t| !t.is_empty())
            })
    });
    let subscribed = sub_btn
        .and_then(|s| s.get("subscribed"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let channel_id = sub_btn
        .and_then(|s| s.get("channelId"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| artist_id.starts_with("UC").then(|| artist_id.to_string()));
    let mix = header
        .pointer("/startRadioButton/buttonRenderer/navigationEndpoint/watchEndpoint/playlistId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let artist_ref = (!name.is_empty()).then(|| ArtistRef {
        name: name.clone(),
        id: Some(ArtistId(artist_id.to_string())),
    });

    let mut top_tracks = Vec::new();
    let mut top_playlist = None;
    let mut albums = Vec::new();
    let mut singles = Vec::new();
    let mut videos = Vec::new();
    let mut library = Vec::new();
    let mut library_list = None;
    let mut similar_artists = Vec::new();
    let mut playlists = Vec::new();
    let mut albums_browse = None;
    let mut singles_browse = None;

    let mut seen_top: HashSet<String> = HashSet::new();
    let mut seen_videos: HashSet<String> = HashSet::new();
    let mut seen_library: HashSet<String> = HashSet::new();
    let mut seen_albums: HashSet<String> = HashSet::new();
    let mut seen_singles: HashSet<String> = HashSet::new();
    let mut seen_artists: HashSet<String> = HashSet::new();
    let mut seen_playlists: HashSet<String> = HashSet::new();

    let mut raw_shelves = Vec::new();
    walk_shelves(root, &mut raw_shelves);
    for raw in raw_shelves {
        let lower = raw.title.trim().to_lowercase();
        let shelf_pid = extract_shelf_playlist_id(raw.node);
        let is_library_shelf = shelf_pid
            .as_deref()
            .is_some_and(|id| id.starts_with("FEmusic_library") || id.starts_with("FEmusic_liked"))
            || lower.contains("from your library")
            || lower.contains("in your library")
            || lower.contains("thư viện của bạn")
            || lower.contains("bibliothèque")
            || lower.contains("bibliothek")
            || lower.contains("biblioteca")
            || lower.contains("ライブラリ")
            || lower.contains("보관함")
            || lower.contains("媒体库")
            || lower.contains("媒體庫")
            || lower.contains("библиотек");

        let mut two_row = Vec::new();
        walk_two_row_items(raw.node, &mut two_row);

        let is_video_title = lower == "videos"
            || lower == "video"
            || lower.starts_with("video")
            || lower.contains("music video")
            || lower.contains("video âm nhạc")
            || lower.contains("비디오")
            || lower.contains("동영상")
            || lower.contains("動画")
            || lower.contains("视频")
            || lower.contains("影片")
            || lower.contains("vídeos")
            || lower.contains("vidéos")
            || lower.contains("видео");
        let is_video_carousel = !raw.is_list_shelf
            && !two_row.is_empty()
            && two_row.iter().all(|c| {
                c.pointer("/navigationEndpoint/watchEndpoint/videoId")
                    .and_then(Value::as_str)
                    .is_some_and(|id| !id.is_empty())
            })
            && two_row.iter().any(|c| {
                matches!(
                    c.pointer("/navigationEndpoint/watchEndpoint/watchEndpointMusicSupportedConfigs/watchEndpointMusicConfig/musicVideoType")
                        .and_then(Value::as_str),
                    Some(
                        "MUSIC_VIDEO_TYPE_OMV"
                            | "MUSIC_VIDEO_TYPE_UGC"
                            | "MUSIC_VIDEO_TYPE_OFFICIAL_SOURCE_MUSIC"
                    )
                )
            });
        let is_video_shelf = !is_library_shelf && (is_video_title || is_video_carousel);

        if is_library_shelf {
            if library_list.is_none() {
                library_list = shelf_pid;
            }
            let mut s_tracks = Vec::new();
            let mut dummy_albums = Vec::new();
            let mut dummy_playlists = Vec::new();
            let mut dummy_artists = Vec::new();
            for card in two_row {
                classify_two_row_card(
                    card,
                    &mut s_tracks,
                    &mut dummy_albums,
                    &mut dummy_playlists,
                    &mut dummy_artists,
                );
            }
            let mut s_list = Vec::new();
            walk_list_items(raw.node, &mut s_list);
            for item in s_list {
                classify_list_item_full(
                    item,
                    artist_ref.as_ref(),
                    &mut s_tracks,
                    &mut dummy_albums,
                    &mut dummy_artists,
                    None,
                );
            }
            for mut t in s_tracks {
                fill_track_artist(&mut t, artist_ref.as_ref());
                if seen_library.insert(t.id.0.clone()) {
                    library.push(t);
                }
            }
            continue;
        }

        if is_video_shelf {
            let mut s_tracks = Vec::new();
            let mut dummy_albums = Vec::new();
            let mut dummy_playlists = Vec::new();
            let mut dummy_artists = Vec::new();
            for card in two_row {
                classify_two_row_card(
                    card,
                    &mut s_tracks,
                    &mut dummy_albums,
                    &mut dummy_playlists,
                    &mut dummy_artists,
                );
            }
            let mut s_list = Vec::new();
            walk_list_items(raw.node, &mut s_list);
            for item in s_list {
                classify_list_item_full(
                    item,
                    artist_ref.as_ref(),
                    &mut s_tracks,
                    &mut dummy_albums,
                    &mut dummy_artists,
                    None,
                );
            }
            for mut t in s_tracks {
                fill_track_artist(&mut t, artist_ref.as_ref());
                if seen_videos.insert(t.id.0.clone()) {
                    videos.push(t);
                }
            }
            continue;
        }

        if raw.is_list_shelf {
            if top_playlist.is_none() {
                top_playlist = shelf_pid;
            }
            let mut s_list = Vec::new();
            walk_list_items(raw.node, &mut s_list);
            let mut s_tracks = Vec::new();
            let mut s_albums = Vec::new();
            let mut dummy_artists = Vec::new();
            for item in s_list {
                classify_list_item_full(
                    item,
                    artist_ref.as_ref(),
                    &mut s_tracks,
                    &mut s_albums,
                    &mut dummy_artists,
                    None,
                );
            }
            for t in s_tracks {
                if seen_top.insert(t.id.0.clone()) {
                    top_tracks.push(t);
                }
            }
            for a in s_albums {
                if seen_albums.insert(a.id.0.clone()) {
                    albums.push(a);
                }
            }
            continue;
        }

        let is_single_shelf =
            lower == "singles" || lower.starts_with("singles") || lower.contains("đĩa đơn");
        let is_album_shelf = !is_single_shelf && lower.contains("album");
        if let Some(ep) = raw
            .node
            .pointer("/header/musicCarouselShelfBasicHeaderRenderer/moreContentButton/buttonRenderer/navigationEndpoint/browseEndpoint")
        {
            if let Some(bid) = ep.get("browseId").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                let params = ep
                    .get("params")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let desc = ArtistReleaseBrowse {
                    browse_id: bid.to_string(),
                    params,
                    single: is_single_shelf,
                };
                if is_single_shelf && singles_browse.is_none() {
                    singles_browse = Some(desc);
                } else if is_album_shelf && albums_browse.is_none() {
                    albums_browse = Some(desc);
                }
            }
        }

        let mut s_tracks = Vec::new();
        let mut s_albums = Vec::new();
        let mut s_playlists = Vec::new();
        let mut s_artists = Vec::new();
        for card in two_row {
            classify_two_row_card(
                card,
                &mut s_tracks,
                &mut s_albums,
                &mut s_playlists,
                &mut s_artists,
            );
        }
        for mut alb in s_albums {
            if alb.artists.is_empty() && !name.is_empty() {
                alb.artists.push(name.clone());
            }
            if is_single_shelf {
                if seen_singles.insert(alb.id.0.clone()) {
                    singles.push(alb);
                }
            } else if seen_albums.insert(alb.id.0.clone()) {
                albums.push(alb);
            }
        }
        for p in s_playlists {
            if seen_playlists.insert(p.id.0.clone()) {
                playlists.push(p);
            }
        }
        for ar in s_artists {
            if seen_artists.insert(ar.id.0.clone()) {
                similar_artists.push(ar);
            }
        }
    }

    if top_tracks.is_empty() && videos.is_empty() && library.is_empty() {
        let mut raw_list = Vec::new();
        walk_list_items(root, &mut raw_list);
        let mut fallback_tracks = Vec::new();
        let mut fallback_albums = Vec::new();
        let mut dummy_artists = Vec::new();
        for item in raw_list {
            classify_list_item_full(
                item,
                artist_ref.as_ref(),
                &mut fallback_tracks,
                &mut fallback_albums,
                &mut dummy_artists,
                None,
            );
        }
        for t in fallback_tracks {
            if seen_top.insert(t.id.0.clone()) {
                top_tracks.push(t);
            }
        }
        for a in fallback_albums {
            if seen_albums.insert(a.id.0.clone()) {
                albums.push(a);
            }
        }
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
            if id.starts_with("MPREb_")
                && !card_title.is_empty()
                && !seen_singles.contains(id)
                && seen_albums.insert(id.to_string())
            {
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
        extras: Box::new(ArtistDetailExtras {
            subscribed,
            channel_id,
            monthly_audience,
            mix,
            top_playlist,
            singles,
            videos,
            library,
            library_list,
            similar_artists,
            playlists,
            albums_browse,
            singles_browse,
        }),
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
        body: String,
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
                    body: r.body.clone(),
                })
                .collect()
        }
    }

    impl HttpTransport for MockTransport {
        fn post_json(
            &self,
            url: &str,
            headers: &[(&str, &str)],
            body: &str,
        ) -> Result<HttpResponse, SourceError> {
            self.captured.lock().expect("lock").push(CapturedRequest {
                url: url.to_string(),
                headers: headers
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
                body: body.to_string(),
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
                      },
                      {
                        "musicShelfRenderer": {
                          "title": { "runs": [{ "text": "Videos" }] },
                          "contents": [{
                            "musicResponsiveListItemRenderer": {
                              "playlistItemData": { "videoId": "MV_HOXWN1" },
                              "flexColumns": [
                                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Yeu Mot Nguoi Co Le (MV)" }] } } },
                                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Lou Hoang" }, { "text": " • " }, { "text": "4:20" }] } } }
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
        assert!(
            captured[1]
                .headers
                .iter()
                .any(|(k, v)| k == "Authorization" && v.starts_with("SAPISIDHASH "))
        );
        assert!(
            captured[1]
                .headers
                .iter()
                .any(|(k, v)| k == "Cookie" && v.contains("SAPISID=SAPI_VAL"))
        );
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
    fn resolve_counterpart_populates_reverse_cache_for_instant_bidirectional_lookup() {
        let cache_dir = temp_cache_dir("ytm-counterpart-bidi");
        let next_resp = json!({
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
                                                                    "videoId": "SONG_BIDI",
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
                                                                        "videoId": "MV_BIDI",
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
        })
        .to_string();
        // Queue strictly ONE HTTP response: the reverse lookup must hit disk cache with 0 network calls.
        let transport = MockTransport::with_posts(vec![HttpResponse {
            status: 200,
            body: next_resp,
        }]);
        let client = YtmClient::with_transport(transport, &cache_dir, Duration::ZERO);

        let fwd = client
            .resolve_counterpart(&TrackId("SONG_BIDI".to_string()), None, None, None)
            .expect("forward counterpart lookup")
            .expect("should resolve forward counterpart");
        assert_eq!(fwd.video_id.as_deref(), Some("MV_BIDI"));

        let rev = client
            .resolve_counterpart(&TrackId("MV_BIDI".to_string()), None, None, None)
            .expect("reverse lookup should hit cache cleanly")
            .expect("reverse counterpart should exist");
        assert_eq!(rev.audio_id.as_deref(), Some("SONG_BIDI"));
        assert_eq!(rev.video_id.as_deref(), Some("MV_BIDI"));
        let _ = std::fs::remove_dir_all(&cache_dir);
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
                                    },
                                    {
                                        "musicShelfRenderer": {
                                            "title": { "runs": [{ "text": "Videos" }] },
                                            "contents": [{
                                                "musicResponsiveListItemRenderer": {
                                                    "playlistItemData": { "videoId": "MV_SONTUNG_1" },
                                                    "flexColumns": [
                                                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Cơn Mưa Xa Dần (MV)" }] } } },
                                                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Sơn Tùng M-TP" }, { "text": " • " }, { "text": "3:55" }] } } }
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

    #[test]
    fn parses_home_chips_and_continuation() {
        let home_body = json!({
            "contents": {
                "singleColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "header": {
                                        "chipCloudRenderer": {
                                            "chips": [
                                                {
                                                    "chipCloudChipRenderer": {
                                                        "text": { "runs": [{ "text": "Relax" }] },
                                                        "isSelected": false,
                                                        "navigationEndpoint": {
                                                            "browseEndpoint": { "params": "chip_relax" }
                                                        }
                                                    }
                                                },
                                                {
                                                    "chipCloudChipRenderer": {
                                                        "text": { "runs": [{ "text": "Energize" }] },
                                                        "isSelected": true
                                                    }
                                                }
                                            ]
                                        }
                                    },
                                    "contents": [{
                                        "musicCarouselShelfRenderer": {
                                            "header": {
                                                "musicCarouselShelfBasicHeaderRenderer": {
                                                    "title": { "runs": [{ "text": "Listen again" }] },
                                                    "strapline": { "runs": [{ "text": "YOU" }] },
                                                    "thumbnail": {
                                                        "musicThumbnailRenderer": {
                                                            "thumbnail": {
                                                                "thumbnails": [{ "url": "https://img/av.jpg", "width": 88, "height": 88 }]
                                                            }
                                                        }
                                                    }
                                                }
                                            },
                                            "contents": [{
                                                "musicTwoRowItemRenderer": {
                                                    "title": { "runs": [{ "text": "Home Song" }] },
                                                    "subtitle": { "runs": [{ "text": "Artist H" }] },
                                                    "navigationEndpoint": { "watchEndpoint": { "videoId": "H_1" } }
                                                }
                                            }]
                                        }
                                    }],
                                    "continuations": [{
                                        "nextContinuationData": { "continuation": "HOME_CONT_1" }
                                    }]
                                }
                            }
                        }
                    }]
                }
            }
        });
        let cont_body = json!({
            "continuationContents": {
                "sectionListContinuation": {
                    "contents": [{
                        "musicCarouselShelfRenderer": {
                            "header": {
                                "musicCarouselShelfBasicHeaderRenderer": {
                                    "title": { "runs": [{ "text": "More picks" }] }
                                }
                            },
                            "contents": [{
                                "musicTwoRowItemRenderer": {
                                    "title": { "runs": [{ "text": "Next Artist" }] },
                                    "subtitle": { "runs": [{ "text": "1M subscribers" }] },
                                    "navigationEndpoint": {
                                        "browseEndpoint": { "browseId": "UC_ART_1" }
                                    }
                                }
                            }]
                        }
                    }],
                    "continuations": [{
                        "nextContinuationData": { "continuation": "HOME_CONT_2" }
                    }]
                }
            }
        });

        let cache_dir = temp_cache_dir("home_cont");
        let _ = fs::remove_dir_all(&cache_dir);
        let transport = MockTransport::with_posts(vec![
            HttpResponse {
                status: 200,
                body: home_body.to_string(),
            },
            HttpResponse {
                status: 200,
                body: cont_body.to_string(),
            },
        ]);
        let client = YtmClient::with_transport(transport, &cache_dir, Duration::ZERO);

        let home = client.get_home_page(Some("chip_relax")).expect("home");
        assert_eq!(home.chips.len(), 2);
        assert_eq!(home.chips[0].params.as_deref(), Some("chip_relax"));
        assert!(home.chips[1].selected);
        assert_eq!(home.continuation.as_deref(), Some("HOME_CONT_1"));
        assert_eq!(home.sections[0].strapline.as_deref(), Some("YOU"));
        assert_eq!(
            home.sections[0].strap_thumb.as_deref(),
            Some("https://img/av.jpg")
        );

        let next = client
            .get_home_continuation("HOME_CONT_1")
            .expect("home cont");
        assert_eq!(next.continuation.as_deref(), Some("HOME_CONT_2"));
        assert_eq!(next.sections[0].artists.len(), 1);
        assert_eq!(next.sections[0].artists[0].id.0, "UC_ART_1");

        let _ = fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn parses_mood_categories_and_mood_playlists() {
        let moods_body = json!({
            "contents": {
                "singleColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "gridRenderer": {
                                            "header": {
                                                "gridHeaderRenderer": {
                                                    "title": { "runs": [{ "text": "Moods & moments" }] }
                                                }
                                            },
                                            "items": [{
                                                "musicNavigationButtonRenderer": {
                                                    "buttonText": { "runs": [{ "text": "Chill" }] },
                                                    "solid": { "leftStripeColor": 0xFF4C_AC4Cu64 },
                                                    "clickCommand": {
                                                        "browseEndpoint": {
                                                            "browseId": "FEmusic_moods_and_genres_category",
                                                            "params": "ggMPOg1uX2NoaWxs"
                                                        }
                                                    }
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
        let category_body = json!({
            "header": {
                "musicHeaderRenderer": {
                    "title": { "runs": [{ "text": "Chill" }] }
                }
            },
            "contents": {
                "singleColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "gridRenderer": {
                                            "header": {
                                                "gridHeaderRenderer": {
                                                    "title": { "runs": [{ "text": "Playlists" }] }
                                                }
                                            },
                                            "items": [{
                                                "musicTwoRowItemRenderer": {
                                                    "title": { "runs": [{ "text": "Chilled Hits" }] },
                                                    "subtitle": { "runs": [{ "text": "YouTube Music" }] },
                                                    "navigationEndpoint": {
                                                        "browseEndpoint": { "browseId": "RDCLAK5uy_chill" }
                                                    }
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

        let cache_dir = temp_cache_dir("moods");
        let _ = fs::remove_dir_all(&cache_dir);
        let transport = MockTransport::with_posts(vec![
            HttpResponse {
                status: 200,
                body: moods_body.to_string(),
            },
            HttpResponse {
                status: 200,
                body: category_body.to_string(),
            },
        ]);
        let client = YtmClient::with_transport(transport, &cache_dir, Duration::ZERO);

        let groups = client.get_mood_categories().expect("mood groups");
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].title, "Moods & moments");
        assert_eq!(groups[0].moods[0].title, "Chill");
        assert_eq!(groups[0].moods[0].params, "ggMPOg1uX2NoaWxs");
        assert_eq!(groups[0].moods[0].color, 0xFF4C_AC4C);

        let page = client
            .get_mood_playlists("ggMPOg1uX2NoaWxs")
            .expect("mood page");
        assert_eq!(page.title, "Chill");
        assert_eq!(page.sections.len(), 1);
        assert_eq!(page.sections[0].playlists[0].id.0, "RDCLAK5uy_chill");

        let _ = fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn parses_search_suggestions_scoped_search_and_continuation() {
        let suggest_body = json!({
            "contents": [
                {
                    "searchSuggestionsSectionRenderer": {
                        "contents": [
                            {
                                "historySuggestionRenderer": {
                                    "suggestion": { "runs": [{ "text": "midnight city" }] },
                                    "serviceEndpoint": {
                                        "feedbackEndpoint": { "feedbackToken": "FB_TOK_1" }
                                    }
                                }
                            },
                            {
                                "searchSuggestionRenderer": {
                                    "suggestion": { "runs": [{ "text": "midnight sky" }] }
                                }
                            }
                        ]
                    }
                },
                {
                    "searchSuggestionsSectionRenderer": {
                        "contents": [
                            {
                                "musicResponsiveListItemRenderer": {
                                    "flexColumns": [
                                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Midnight City" }] } } },
                                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Song" }, { "text": " • " }, { "text": "M83" }] } } }
                                    ],
                                    "playlistItemData": { "videoId": "VID_SUG_1" }
                                }
                            }
                        ]
                    }
                }
            ]
        });
        let scoped_body = json!({
            "contents": {
                "tabbedSearchResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [
                                        {
                                            "musicShelfRenderer": {
                                                "title": { "runs": [{ "text": "Songs" }] },
                                                "bottomEndpoint": {
                                                    "searchEndpoint": { "params": "SONGS_MORE_P" }
                                                },
                                                "contents": [{
                                                    "musicResponsiveListItemRenderer": {
                                                        "flexColumns": [
                                                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Lib Track" }] } } },
                                                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Artist L" }, { "text": " • " }, { "text": "3:15" }] } } }
                                                        ],
                                                        "playlistItemData": { "videoId": "LIB_1" }
                                                    }
                                                }]
                                            }
                                        },
                                        {
                                            "musicShelfRenderer": {
                                                "title": { "runs": [{ "text": "Videos" }] },
                                                "continuations": [{
                                                    "nextContinuationData": { "continuation": "VID_CONT_1" }
                                                }],
                                                "contents": [{
                                                    "musicResponsiveListItemRenderer": {
                                                        "flexColumns": [
                                                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Lib Video" }] } } },
                                                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Artist V" }, { "text": " • " }, { "text": "4:00" }] } } }
                                                        ],
                                                        "playlistItemData": { "videoId": "VID_1" }
                                                    }
                                                }]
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
        let cont_body = json!({
            "continuationContents": {
                "musicShelfContinuation": {
                    "contents": [{
                        "musicResponsiveListItemRenderer": {
                            "flexColumns": [
                                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Page Two Track" }] } } },
                                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Artist P" }, { "text": " • " }, { "text": "2:45" }] } } }
                            ],
                            "playlistItemData": { "videoId": "PAGE_2" }
                        }
                    }],
                    "continuations": [{
                        "nextContinuationData": { "continuation": "NEXT_PAGE_3" }
                    }]
                }
            }
        });

        let cache_dir = temp_cache_dir("search_ext");
        let _ = fs::remove_dir_all(&cache_dir);
        let transport = MockTransport::with_posts(vec![
            HttpResponse {
                status: 200,
                body: suggest_body.to_string(),
            },
            HttpResponse {
                status: 200,
                body: json!({ "feedbackResponses": [{ "isProcessed": true }] }).to_string(),
            },
            HttpResponse {
                status: 200,
                body: scoped_body.to_string(),
            },
            HttpResponse {
                status: 200,
                body: cont_body.to_string(),
            },
        ]);
        let client = YtmClient::with_transport(transport, &cache_dir, Duration::ZERO);
        let netscape = ".youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tSAPI_VAL\n.youtube.com\tTRUE\t/\tTRUE\t0\tLOGIN_INFO\tLOGIN_VAL\n";
        client.set_auth_cookies(AuthCookies::from_netscape_text(netscape));

        let sug = client.get_search_suggestions("midnight").expect("suggest");
        assert_eq!(sug.terms.len(), 2);
        assert_eq!(sug.terms[0].text, "midnight city");
        assert_eq!(sug.terms[0].forget_token.as_deref(), Some("FB_TOK_1"));
        assert_eq!(sug.terms[1].forget_token, None);
        assert_eq!(sug.tracks[0].id.0, "VID_SUG_1");

        client.forget_search_suggestion("FB_TOK_1").expect("forget");

        let lib = client
            .search_scoped("lib", SearchScope::Library)
            .expect("scoped lib");
        assert_eq!(lib.tracks.len(), 1);
        assert_eq!(lib.videos.len(), 1);
        assert_eq!(lib.videos[0].id.0, "VID_1");
        assert_eq!(
            lib.tracks_continuation.as_deref(),
            Some("params:SONGS_MORE_P")
        );
        assert_eq!(lib.videos_continuation.as_deref(), Some("VID_CONT_1"));

        let page = client
            .get_search_continuation("lib", "VID_CONT_1")
            .expect("cont");
        assert_eq!(page.tracks.len(), 1);
        assert_eq!(page.tracks[0].id.0, "PAGE_2");
        assert_eq!(page.continuation.as_deref(), Some("NEXT_PAGE_3"));

        let _ = fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn fetches_related_account_info_and_uploads() {
        let next_body = json!({
            "contents": {
                "singleColumnMusicWatchNextResultsRenderer": {
                    "tabbedRenderer": {
                        "watchNextTabbedResultsRenderer": {
                            "tabs": [{
                                "tabRenderer": {
                                    "title": "Related",
                                    "endpoint": { "browseEndpoint": { "browseId": "MPTRt_RELATED_1" } }
                                }
                            }]
                        }
                    }
                }
            }
        });
        let related_browse = json!({
            "contents": {
                "sectionListRenderer": {
                    "contents": [{
                        "musicCarouselShelfRenderer": {
                            "header": {
                                "musicCarouselShelfBasicHeaderRenderer": {
                                    "title": { "runs": [{ "text": "You might also like" }] }
                                }
                            },
                            "contents": [{
                                "musicTwoRowItemRenderer": {
                                    "title": { "runs": [{ "text": "Similar Song" }] },
                                    "subtitle": { "runs": [{ "text": "Artist R" }] },
                                    "navigationEndpoint": { "watchEndpoint": { "videoId": "REL_1" } }
                                }
                            }]
                        }
                    }]
                }
            }
        });
        let account_body = json!({
            "actions": [{
                "openPopupAction": {
                    "popup": {
                        "multiPageMenuRenderer": {
                            "header": {
                                "activeAccountHeaderRenderer": {
                                    "accountName": { "runs": [{ "text": "Test Listener" }] },
                                    "channelHandle": { "runs": [{ "text": "@testlistener" }] },
                                    "accountPhoto": {
                                        "thumbnails": [
                                            { "url": "https://img/a64.jpg", "width": 64, "height": 64 },
                                            { "url": "https://img/a256.jpg", "width": 256, "height": 256 }
                                        ]
                                    }
                                }
                            }
                        }
                    }
                }
            }]
        });
        let uploads_body = json!({
            "contents": {
                "singleColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "musicShelfRenderer": {
                                            "contents": [{
                                                "musicResponsiveListItemRenderer": {
                                                    "flexColumns": [
                                                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Uploaded Track" }] } } },
                                                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Indie Me" }, { "text": " • " }, { "text": "3:01" }] } } }
                                                    ],
                                                    "playlistItemData": { "videoId": "UP_1" }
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

        let cache_dir = temp_cache_dir("rel_acc_up");
        let _ = fs::remove_dir_all(&cache_dir);
        let transport = MockTransport::with_posts(vec![
            HttpResponse {
                status: 200,
                body: next_body.to_string(),
            },
            HttpResponse {
                status: 200,
                body: related_browse.to_string(),
            },
            HttpResponse {
                status: 200,
                body: account_body.to_string(),
            },
            HttpResponse {
                status: 200,
                body: uploads_body.to_string(),
            },
        ]);
        let client = YtmClient::with_transport(transport, &cache_dir, Duration::ZERO);

        assert!(client.get_account_info().expect("anon account").is_none());
        assert!(matches!(
            client.get_uploaded_songs(),
            Err(SourceError::AuthRequired)
        ));

        let rel = client
            .get_related(&TrackId("SONG_1".to_string()))
            .expect("related");
        assert_eq!(rel.len(), 1);
        assert_eq!(rel[0].tracks[0].id.0, "REL_1");

        let netscape = ".youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tSAPI_VAL\n.youtube.com\tTRUE\t/\tTRUE\t0\tLOGIN_INFO\tLOGIN_VAL\n";
        client.set_auth_cookies(AuthCookies::from_netscape_text(netscape));
        let acc = client.get_account_info().expect("acc").expect("some acc");
        assert_eq!(acc.name.as_deref(), Some("Test Listener"));
        assert_eq!(acc.handle.as_deref(), Some("@testlistener"));
        assert_eq!(acc.photo_url.as_deref(), Some("https://img/a256.jpg"));

        let uploads = client.get_uploaded_songs().expect("uploads");
        assert_eq!(uploads.len(), 1);
        assert_eq!(uploads[0].id.0, "UP_1");
        assert_eq!(uploads[0].duration_secs, Some(181));

        let _ = fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn fetches_library_albums_artists_and_artist_releases_with_shelves() {
        let albums_body = json!({
            "contents": {
                "singleColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "gridRenderer": {
                                            "items": [{
                                                "musicTwoRowItemRenderer": {
                                                    "title": { "runs": [{ "text": "Saved Album" }] },
                                                    "subtitle": { "runs": [{ "text": "Artist A" }] },
                                                    "navigationEndpoint": {
                                                        "browseEndpoint": { "browseId": "MPREb_LIB_1" }
                                                    }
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
        let artists_body = json!({
            "contents": {
                "singleColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "musicShelfRenderer": {
                                            "contents": [{
                                                "musicResponsiveListItemRenderer": {
                                                    "flexColumns": [
                                                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Sub Artist" }] } } },
                                                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "2M subscribers" }] } } }
                                                    ],
                                                    "navigationEndpoint": {
                                                        "browseEndpoint": { "browseId": "UC_SUB_1" }
                                                    }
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
        let artist_detail_body = json!({
            "header": {
                "musicImmersiveHeaderRenderer": {
                    "title": { "runs": [{ "text": "Full Artist" }] },
                    "subscriptionButton": {
                        "subscribeButtonRenderer": {
                            "channelId": "UC_CH_99",
                            "subscribed": true,
                            "subscriberCountText": { "runs": [{ "text": "5M" }] }
                        }
                    }
                }
            },
            "contents": {
                "singleColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [
                                        {
                                            "musicCarouselShelfRenderer": {
                                                "header": {
                                                    "musicCarouselShelfBasicHeaderRenderer": {
                                                        "title": { "runs": [{ "text": "Albums" }] },
                                                        "moreContentButton": {
                                                            "buttonRenderer": {
                                                                "navigationEndpoint": {
                                                                    "browseEndpoint": {
                                                                        "browseId": "MPAD_ALBUMS",
                                                                        "params": "ALB_PARAMS"
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }
                                                },
                                                "contents": [{
                                                    "musicTwoRowItemRenderer": {
                                                        "title": { "runs": [{ "text": "Studio One" }] },
                                                        "subtitle": { "runs": [{ "text": "2024" }] },
                                                        "navigationEndpoint": { "browseEndpoint": { "browseId": "MPREb_S1" } }
                                                    }
                                                }]
                                            }
                                        },
                                        {
                                            "musicCarouselShelfRenderer": {
                                                "header": {
                                                    "musicCarouselShelfBasicHeaderRenderer": {
                                                        "title": { "runs": [{ "text": "Singles & EPs" }] }
                                                    }
                                                },
                                                "contents": [{
                                                    "musicTwoRowItemRenderer": {
                                                        "title": { "runs": [{ "text": "Single Track" }] },
                                                        "subtitle": { "runs": [{ "text": "2025" }] },
                                                        "navigationEndpoint": { "browseEndpoint": { "browseId": "MPREb_SG1" } }
                                                    }
                                                }]
                                            }
                                        },
                                        {
                                            "musicCarouselShelfRenderer": {
                                                "header": {
                                                    "musicCarouselShelfBasicHeaderRenderer": {
                                                        "title": { "runs": [{ "text": "Fans might also like" }] }
                                                    }
                                                },
                                                "contents": [{
                                                    "musicTwoRowItemRenderer": {
                                                        "title": { "runs": [{ "text": "Peer Artist" }] },
                                                        "navigationEndpoint": { "browseEndpoint": { "browseId": "UC_PEER_1" } }
                                                    }
                                                }]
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
        let releases_page_body = json!({
            "contents": {
                "singleColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "gridRenderer": {
                                            "items": [{
                                                "musicTwoRowItemRenderer": {
                                                    "title": { "runs": [{ "text": "Older Album" }] },
                                                    "subtitle": { "runs": [{ "text": "2021" }] },
                                                    "navigationEndpoint": { "browseEndpoint": { "browseId": "MPREb_OLD" } }
                                                }
                                            }],
                                            "continuations": [{
                                                "nextContinuationData": { "continuation": "REL_CONT_2" }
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

        let cache_dir = temp_cache_dir("lib_albums_artists");
        let _ = fs::remove_dir_all(&cache_dir);
        let transport = MockTransport::with_posts(vec![
            HttpResponse {
                status: 200,
                body: albums_body.to_string(),
            },
            HttpResponse {
                status: 200,
                body: artists_body.to_string(),
            },
            HttpResponse {
                status: 200,
                body: artist_detail_body.to_string(),
            },
            HttpResponse {
                status: 200,
                body: releases_page_body.to_string(),
            },
        ]);
        let client = YtmClient::with_transport(transport, &cache_dir, Duration::ZERO);

        assert!(matches!(
            client.get_library_albums(),
            Err(SourceError::AuthRequired)
        ));
        assert!(matches!(
            client.get_library_artists(),
            Err(SourceError::AuthRequired)
        ));

        let netscape = ".youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tSAPI_VAL\n.youtube.com\tTRUE\t/\tTRUE\t0\tLOGIN_INFO\tLOGIN_VAL\n";
        client.set_auth_cookies(AuthCookies::from_netscape_text(netscape));

        let lib_albums = client.get_library_albums().expect("lib albums");
        assert_eq!(lib_albums.len(), 1);
        assert_eq!(lib_albums[0].id.0, "MPREb_LIB_1");

        let lib_artists = client.get_library_artists().expect("lib artists");
        assert_eq!(lib_artists.len(), 1);
        assert_eq!(lib_artists[0].id.0, "UC_SUB_1");

        let artist = client
            .get_artist(&ArtistId("UC_CH_99".to_string()))
            .expect("artist");
        assert!(artist.extras.subscribed);
        assert_eq!(artist.extras.channel_id.as_deref(), Some("UC_CH_99"));
        assert_eq!(artist.albums.len(), 1);
        assert_eq!(artist.albums[0].id.0, "MPREb_S1");
        assert_eq!(artist.extras.singles.len(), 1);
        assert_eq!(artist.extras.singles[0].id.0, "MPREb_SG1");
        assert_eq!(artist.extras.similar_artists.len(), 1);
        assert_eq!(artist.extras.similar_artists[0].id.0, "UC_PEER_1");
        let rel_src = artist.extras.albums_browse.expect("albums browse");
        assert_eq!(rel_src.browse_id, "MPAD_ALBUMS");
        assert_eq!(rel_src.params, "ALB_PARAMS");

        let rel_page = client
            .get_artist_releases(&rel_src.browse_id, &rel_src.params, None)
            .expect("releases page");
        assert_eq!(rel_page.albums.len(), 1);
        assert_eq!(rel_page.albums[0].id.0, "MPREb_OLD");
        assert_eq!(rel_page.continuation.as_deref(), Some("REL_CONT_2"));

        let _ = fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn saves_subscribes_rates_and_manages_playlists() {
        let playlist_detail_body = json!({
            "header": {
                "musicEditablePlaylistDetailHeaderRenderer": {
                    "header": {
                        "musicResponsiveHeaderRenderer": {
                            "title": { "runs": [{ "text": "My Owned List" }] }
                        }
                    }
                }
            },
            "contents": {
                "singleColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "musicPlaylistShelfRenderer": {
                                            "contents": [{
                                                "musicResponsiveListItemRenderer": {
                                                    "flexColumns": [
                                                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Song One" }] } } },
                                                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Artist O" }] } } }
                                                    ],
                                                    "playlistItemData": {
                                                        "videoId": "VID_O1",
                                                        "playlistSetVideoId": "SET_ID_1"
                                                    }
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
        let album_detail_body = json!({
            "header": {
                "musicResponsiveHeaderRenderer": {
                    "title": { "runs": [{ "text": "Saveable Album" }] },
                    "buttons": [{
                        "musicPlayButtonRenderer": {
                            "playNavigationEndpoint": {
                                "watchPlaylistEndpoint": { "playlistId": "OLAK5uy_SAV" }
                            }
                        }
                    }]
                }
            }
        });
        let rating_next_body = json!({
            "playerOverlays": {
                "playerOverlayRenderer": {
                    "actions": [{
                        "likeButtonRenderer": {
                            "likeStatus": "DISLIKE"
                        }
                    }]
                }
            }
        });

        let cache_dir = temp_cache_dir("playlist_crud_rating");
        let _ = fs::remove_dir_all(&cache_dir);
        let transport = MockTransport::with_posts(vec![
            HttpResponse {
                status: 200,
                body: json!({}).to_string(),
            }, // save_playlist_to_library
            HttpResponse {
                status: 200,
                body: json!({}).to_string(),
            }, // set_subscription
            HttpResponse {
                status: 200,
                body: rating_next_body.to_string(),
            }, // get_track_rating
            HttpResponse {
                status: 200,
                body: json!({}).to_string(),
            }, // set_track_rating
            HttpResponse {
                status: 200,
                body: json!({ "playlistId": "PL_NEW_1" }).to_string(),
            }, // create_playlist
            HttpResponse {
                status: 200,
                body: json!({}).to_string(),
            }, // edit_playlist
            HttpResponse {
                status: 200,
                body: json!({}).to_string(),
            }, // add_playlist_items
            HttpResponse {
                status: 200,
                body: json!({}).to_string(),
            }, // move_playlist_item
            HttpResponse {
                status: 200,
                body: json!({}).to_string(),
            }, // remove_playlist_items
            HttpResponse {
                status: 200,
                body: json!({}).to_string(),
            }, // delete_playlist
            HttpResponse {
                status: 200,
                body: playlist_detail_body.to_string(),
            }, // get_playlist
            HttpResponse {
                status: 200,
                body: album_detail_body.to_string(),
            }, // get_album
        ]);
        let client = YtmClient::with_transport(transport, &cache_dir, Duration::ZERO);
        let netscape = ".youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tSAPI_VAL\n.youtube.com\tTRUE\t/\tTRUE\t0\tLOGIN_INFO\tLOGIN_VAL\n";
        client.set_auth_cookies(AuthCookies::from_netscape_text(netscape));

        client
            .save_playlist_to_library("VLPL_123", true)
            .expect("save pl");
        client.set_subscription("UC_SUB_99", true).expect("sub");
        assert_eq!(
            client
                .get_track_rating(&TrackId("V_1".to_string()))
                .expect("rating"),
            Some(TrackRating::Dislike)
        );
        client
            .set_track_rating(&TrackId("V_1".to_string()), TrackRating::Dislike)
            .expect("set dislike");

        let created = client
            .create_playlist("Roadtrip", &["V_1".to_string()])
            .expect("create");
        assert_eq!(created.0, "PL_NEW_1");

        client
            .edit_playlist(&created, "Roadtrip 2", "Desc", Some("PUBLIC"))
            .expect("edit");
        client
            .add_playlist_items(&created, &["V_2".to_string()], true)
            .expect("add");
        client
            .move_playlist_item(&created, "SET_ID_1", Some("SET_ID_2"))
            .expect("move");
        client
            .remove_playlist_items(&created, &[("V_1".to_string(), "SET_ID_1".to_string())])
            .expect("remove");
        client.delete_playlist(&created).expect("delete");

        let detail = client.get_playlist(&created).expect("playlist detail");
        assert!(detail.owned);
        assert_eq!(detail.title, "My Owned List");
        assert_eq!(detail.set_video_ids, vec![Some("SET_ID_1".to_string())]);

        let alb = client
            .get_album(&AlbumId("MPREb_1".to_string()))
            .expect("album");
        assert_eq!(alb.audio_playlist_id.as_deref(), Some("OLAK5uy_SAV"));

        let captured = client.transport.captured();
        assert!(captured[0].url.contains("/like/like"));
        assert!(captured[1].url.contains("/subscription/subscribe"));
        assert!(captured[2].url.contains("/youtubei/v1/next"));
        assert!(captured[3].url.contains("/like/dislike"));
        assert!(captured[4].url.contains("/playlist/create"));
        assert!(captured[5].url.contains("/browse/edit_playlist"));
        assert!(captured[9].url.contains("/playlist/delete"));

        let _ = fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn applies_locale_hl_gl_to_innertube_context_and_cache() {
        let explore_us = json!({
            "contents": {
                "singleColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "musicCarouselShelfRenderer": {
                                            "header": {
                                                "musicCarouselShelfBasicHeaderRenderer": {
                                                    "title": { "runs": [{ "text": "Charts US" }] }
                                                }
                                            },
                                            "contents": [{
                                                "musicTwoRowItemRenderer": {
                                                    "title": { "runs": [{ "text": "US Top 100" }] },
                                                    "navigationEndpoint": {
                                                        "browseEndpoint": { "browseId": "PL_US_100" }
                                                    }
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
        let explore_vn = json!({
            "contents": {
                "singleColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "musicCarouselShelfRenderer": {
                                            "header": {
                                                "musicCarouselShelfBasicHeaderRenderer": {
                                                    "title": { "runs": [{ "text": "Bảng xếp hạng VN" }] }
                                                }
                                            },
                                            "contents": [{
                                                "musicTwoRowItemRenderer": {
                                                    "title": { "runs": [{ "text": "Top 100 Vietnam" }] },
                                                    "navigationEndpoint": {
                                                        "browseEndpoint": { "browseId": "PL_VN_100" }
                                                    }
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

        let cache_dir = temp_cache_dir("locale_hl_gl");
        let _ = fs::remove_dir_all(&cache_dir);
        let transport = MockTransport::with_posts(vec![
            HttpResponse {
                status: 200,
                body: explore_us.to_string(),
            },
            HttpResponse {
                status: 200,
                body: explore_vn.to_string(),
            },
        ]);
        let client = YtmClient::with_transport(transport, &cache_dir, Duration::ZERO);

        let us_feed = client.get_explore().expect("us explore");
        assert_eq!(us_feed.sections[0].title, "Charts US");

        client.set_locale("vi", "VN");
        let vn_feed = client.get_explore().expect("vn explore");
        assert_eq!(vn_feed.sections[0].title, "Bảng xếp hạng VN");

        let captured = client.transport.captured();
        assert_eq!(captured.len(), 2);
        let body0: Value = serde_json::from_str(&captured[0].body).expect("json 0");
        assert_eq!(body0["context"]["client"]["hl"], "en");
        assert_eq!(body0["context"]["client"]["gl"], "US");
        let body1: Value = serde_json::from_str(&captured[1].body).expect("json 1");
        assert_eq!(body1["context"]["client"]["hl"], "vi");
        assert_eq!(body1["context"]["client"]["gl"], "VN");
        assert!(
            captured[1]
                .headers
                .iter()
                .any(|(k, v)| k == "Accept-Language" && v == "vi-VN,vi;q=0.9")
        );

        let _ = fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn rejects_wrong_artist_mv_and_prefers_videos_shelf_in_counterpart_fallback() {
        let mk = |id: &str, title: &str, artist: &str, dur: u32| TrackSummary {
            id: TrackId(id.to_string()),
            title: title.to_string(),
            artists: vec![artist.to_string()],
            artist_refs: Vec::new(),
            album: None,
            duration_secs: Some(dur),
            thumbnails: Vec::new(),
        };

        let wrong_artist_candidates = vec![mk(
            "WRONG_MV_01",
            "Blinding Lights (Official Music Video)",
            "Someone Else",
            210,
        )];
        let rejected = pick_best_music_video_candidate(
            "J7p4bzqLvCw",
            "Blinding Lights",
            Some("The Weeknd"),
            Some(200),
            &wrong_artist_candidates,
        );
        assert_eq!(rejected, None, "wrong-artist OMV must not pass");

        let cache_dir = temp_cache_dir("ytm-counterpart-videos-shelf");
        let _ = fs::remove_dir_all(&cache_dir);
        let empty_next = json!({ "contents": {} }).to_string();
        let mixed_search = json!({
            "contents": {
                "tabbedSearchResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [
                                        {
                                            "musicShelfRenderer": {
                                                "title": { "runs": [{ "text": "Songs" }] },
                                                "contents": [{
                                                    "musicResponsiveListItemRenderer": {
                                                        "playlistItemData": { "videoId": "J7p4bzqLvCw" },
                                                        "flexColumns": [
                                                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Blinding Lights" }] } } },
                                                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "The Weeknd" }] } } }
                                                        ]
                                                    }
                                                }]
                                            }
                                        },
                                        {
                                            "musicShelfRenderer": {
                                                "title": { "runs": [{ "text": "Videos" }] },
                                                "contents": [{
                                                    "musicResponsiveListItemRenderer": {
                                                        "playlistItemData": { "videoId": "4NRXx6U8ABQ" },
                                                        "flexColumns": [
                                                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Blinding Lights (Official Music Video)" }] } } },
                                                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "The Weeknd" }, { "text": " • " }, { "text": "4:23" }] } } }
                                                        ]
                                                    }
                                                }]
                                            }
                                        }
                                    ]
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
                body: mixed_search,
            },
        ]);
        let client = YtmClient::with_transport(transport, &cache_dir, Duration::ZERO);
        let picked = client
            .resolve_counterpart(
                &TrackId("J7p4bzqLvCw".to_string()),
                Some("Blinding Lights (feat. Someone)"),
                Some("The Weeknd"),
                Some(200),
            )
            .expect("resolve counterpart")
            .expect("should resolve OMV from Videos shelf even when Songs is non-empty");
        assert_eq!(picked.video_id.as_deref(), Some("4NRXx6U8ABQ"));
        let captured = client.transport.captured();
        let search_body: Value = serde_json::from_str(&captured[1].body).expect("search body");
        assert_eq!(search_body["query"], "Blinding Lights The Weeknd");

        let _ = fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn parses_home_immersive_shelf_and_continuation_item_renderer_with_ctoken_url() {
        let cache_dir = temp_cache_dir("home-immersive-cont");
        let _ = fs::remove_dir_all(&cache_dir);

        let home_body = json!({
            "contents": {
                "singleColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [
                                        {
                                            "musicImmersiveCarouselShelfRenderer": {
                                                "header": {
                                                    "musicCarouselShelfBasicHeaderRenderer": {
                                                        "title": { "runs": [{ "text": "Mixed for you" }] }
                                                    }
                                                },
                                                "contents": [{
                                                    "musicTwoRowItemRenderer": {
                                                        "title": { "runs": [{ "text": "Supermix" }] },
                                                        "navigationEndpoint": { "browseEndpoint": { "browseId": "VLRDM" } }
                                                    }
                                                }]
                                            }
                                        },
                                        {
                                            "continuationItemRenderer": {
                                                "continuationEndpoint": {
                                                    "continuationCommand": {
                                                        "token": "HOME+TOKEN/1="
                                                    }
                                                }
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
        let cont_body = json!({
            "onResponseReceivedActions": [{
                "appendContinuationItemsAction": {
                    "continuationItems": [
                        {
                            "musicCarouselShelfRenderer": {
                                "header": {
                                    "musicCarouselShelfBasicHeaderRenderer": {
                                        "title": { "runs": [{ "text": "More picks" }] }
                                    }
                                },
                                "contents": [{
                                    "musicTwoRowItemRenderer": {
                                        "title": { "runs": [{ "text": "Chill Mix" }] },
                                        "navigationEndpoint": { "browseEndpoint": { "browseId": "VLCHILL" } }
                                    }
                                }]
                            }
                        },
                        {
                            "continuationItemRenderer": {
                                "continuationEndpoint": {
                                    "continuationCommand": {
                                        "token": "HOME_TOKEN_2"
                                    }
                                }
                            }
                        }
                    ]
                }
            }]
        });

        let transport = MockTransport::with_posts(vec![
            HttpResponse {
                status: 200,
                body: home_body.to_string(),
            },
            HttpResponse {
                status: 200,
                body: cont_body.to_string(),
            },
        ]);
        let client = YtmClient::with_transport(transport, &cache_dir, Duration::ZERO);

        let feed = client.get_home_page(None).expect("home feed");
        assert_eq!(feed.sections.len(), 1);
        assert_eq!(feed.sections[0].title, "Mixed for you");
        assert_eq!(feed.continuation.as_deref(), Some("HOME+TOKEN/1="));

        let next = client
            .get_home_continuation("HOME+TOKEN/1=")
            .expect("home continuation");
        assert_eq!(next.sections.len(), 1);
        assert_eq!(next.sections[0].title, "More picks");
        assert_eq!(next.continuation.as_deref(), Some("HOME_TOKEN_2"));

        let captured = client.transport.captured();
        assert!(
            captured[1]
                .url
                .contains("ctoken=HOME%2BTOKEN%2F1%3D&continuation=HOME%2BTOKEN%2F1%3D&type=next")
        );

        let _ = fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn extracts_top_result_artist_from_music_card_shelf_before_other_artists() {
        let body = json!({
            "contents": {
                "tabbedSearchResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [
                                        {
                                            "musicCardShelfRenderer": {
                                                "title": {
                                                    "runs": [{
                                                        "text": "TWICE",
                                                        "navigationEndpoint": {
                                                            "browseEndpoint": { "browseId": "UCzgxx_DM2Dcb9Y1spb9mUJA" }
                                                        }
                                                    }]
                                                },
                                                "subtitle": {
                                                    "runs": [{ "text": "Artist • 18.5M monthly audience" }]
                                                },
                                                "thumbnail": {
                                                    "musicThumbnailRenderer": {
                                                        "thumbnail": {
                                                            "thumbnails": [{ "url": "https://img.example/twice.jpg", "width": 544, "height": 544 }]
                                                        }
                                                    }
                                                }
                                            }
                                        },
                                        {
                                            "musicShelfRenderer": {
                                                "title": { "runs": [{ "text": "Artists" }] },
                                                "contents": [{
                                                    "musicResponsiveListItemRenderer": {
                                                        "navigationEndpoint": {
                                                            "browseEndpoint": { "browseId": "UC_OTHER_TWICE" }
                                                        },
                                                        "flexColumns": [
                                                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "twice (other)" }] } } },
                                                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Artist" }] } } }
                                                        ]
                                                    }
                                                }]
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

        let parsed = parse_search_results(&body);
        assert_eq!(parsed.artists.len(), 2);
        assert_eq!(parsed.artists[0].name, "TWICE");
        assert_eq!(parsed.artists[0].id.0, "UCzgxx_DM2Dcb9Y1spb9mUJA");
        assert_eq!(parsed.artists[1].id.0, "UC_OTHER_TWICE");
    }

    #[test]
    fn enriches_search_with_videos_filter_when_unfiltered_has_no_videos_shelf() {
        let unfiltered_no_videos = json!({
            "contents": {
                "tabbedSearchResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "musicShelfRenderer": {
                                            "title": { "runs": [{ "text": "Songs" }] },
                                            "contents": [{
                                                "musicResponsiveListItemRenderer": {
                                                    "playlistItemData": { "videoId": "SONG_TWICE_1" },
                                                    "flexColumns": [
                                                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "What is Love?" }] } } },
                                                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "TWICE" }, { "text": " • " }, { "text": "3:28" }] } } }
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

        let videos_filtered = json!({
            "contents": {
                "tabbedSearchResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "musicShelfRenderer": {
                                            "title": { "runs": [{ "text": "Music videos" }] },
                                            "contents": [{
                                                "musicResponsiveListItemRenderer": {
                                                    "playlistItemData": { "videoId": "i0p1bmr0EmE" },
                                                    "flexColumns": [
                                                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "TWICE \"What is Love?\" M/V" }] } } },
                                                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "TWICE" }, { "text": " • " }, { "text": "3:43" }] } } }
                                                    ]
                                                }
                                            }],
                                            "continuations": [{
                                                "nextContinuationData": { "continuation": "VIDEO_NEXT_PAGE_1" }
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

        let cache_dir =
            std::env::temp_dir().join(format!("yourust_video_enrich_{}", std::process::id()));
        let _ = fs::remove_dir_all(&cache_dir);
        let transport = MockTransport::with_posts(vec![
            HttpResponse {
                status: 200,
                body: unfiltered_no_videos.to_string(),
            },
            HttpResponse {
                status: 200,
                body: videos_filtered.to_string(),
            },
        ]);
        let client = YtmClient::with_transport(transport, &cache_dir, Duration::ZERO);

        let res = client
            .search("twice what is love")
            .expect("video enriched search");
        assert_eq!(res.tracks.len(), 1);
        assert_eq!(res.videos.len(), 1);
        assert_eq!(res.videos[0].id.0, "i0p1bmr0EmE");
        assert_eq!(res.videos[0].duration_secs, Some(223));
        assert_eq!(
            res.videos_continuation.as_deref(),
            Some("VIDEO_NEXT_PAGE_1")
        );

        let _ = fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn fetches_comments_token_from_engagement_panel_and_returns_comments_off_when_missing() {
        let next_with_comments = json!({
            "engagementPanels": [
                {
                    "engagementPanelSectionListRenderer": {
                        "targetId": "engagement-panel-comments-section",
                        "content": {
                            "sectionListRenderer": {
                                "contents": [{
                                    "itemSectionRenderer": {
                                        "contents": [{
                                            "continuationItemRenderer": {
                                                "continuationEndpoint": {
                                                    "continuationCommand": { "token": "COMMENTS_TOK_1" }
                                                }
                                            }
                                        }]
                                    }
                                }]
                            }
                        }
                    }
                }
            ]
        });
        let comments_page = json!({
            "onResponseReceivedEndpoints": [{
                "reloadContinuationItemsCommand": {
                    "continuationItems": []
                }
            }]
        });
        let next_without_comments = json!({ "engagementPanels": [] });

        let cache_dir =
            std::env::temp_dir().join(format!("yourust_comments_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&cache_dir);
        let transport = MockTransport::with_posts(vec![
            HttpResponse {
                status: 200,
                body: next_with_comments.to_string(),
            },
            HttpResponse {
                status: 200,
                body: comments_page.to_string(),
            },
            HttpResponse {
                status: 200,
                body: next_without_comments.to_string(),
            },
        ]);
        let client = YtmClient::with_transport(transport, &cache_dir, Duration::ZERO);

        let page = client
            .get_comments(&TrackId("w4nihuYVTW0".to_string()))
            .expect("comments page ok");
        assert!(page.get("onResponseReceivedEndpoints").is_some());

        let off = client
            .get_comments(&TrackId("disabled123".to_string()))
            .expect("comments off fallback");
        assert_eq!(off["commentsOff"], true);

        let _ = fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn parses_structured_track_credits_from_art_track_description() {
        let desc = "Provided to YouTube by JYP Entertainment\n\nWhat is Love? · TWICE\n\nWhat is Love?\n\n℗ 2018 JYP Entertainment\n\nReleased on: 2018-04-09\n\nComposer: J.Y. Park\nLyricist: J.Y. Park\nComposer: Lee Woo Min\nAuto-generated by YouTube.";
        let credits = parse_credits_from_description(desc);
        assert_eq!(credits[0].role, "Provided by");
        assert_eq!(credits[0].names, vec!["JYP Entertainment"]);
        assert_eq!(credits[2].role, "Released on");
        assert_eq!(credits[2].names, vec!["2018-04-09"]);
        let composers = credits
            .iter()
            .find(|c| c.role == "Composer")
            .expect("composer credit");
        assert_eq!(composers.names, vec!["J.Y. Park", "Lee Woo Min"]);
    }

    #[test]
    fn extracts_playlist_ids_containing_track_from_add_to_playlist() {
        let body = json!({
            "contents": [{
                "addToPlaylistRenderer": {
                    "playlists": [
                        {
                            "playlistAddToOptionRenderer": {
                                "playlistId": "PL_MATCH_1",
                                "containsSelectedVideos": "ALL"
                            }
                        },
                        {
                            "playlistAddToOptionRenderer": {
                                "playlistId": "PL_OTHER_2",
                                "containsSelectedVideos": "NONE"
                            }
                        },
                        {
                            "playlistAddToOptionRenderer": {
                                "playlistId": "LM",
                                "containsSelectedVideos": "ALL"
                            }
                        }
                    ]
                }
            }]
        });
        let ids = parse_playlists_containing_track(&body);
        assert!(ids.contains("PL_MATCH_1"));
        assert!(ids.contains("LM"));
        assert!(!ids.contains("PL_OTHER_2"));
    }

    #[test]
    fn lists_brand_account_channels_and_injects_page_id_header_and_context() {
        let cache_dir = temp_cache_dir("brand-channels");
        let _ = fs::remove_dir_all(&cache_dir);

        let accounts_body = json!({
            "actions": [{
                "getMultiPageMenuAction": {
                    "menu": {
                        "multiPageMenuRenderer": {
                            "sections": [{
                                "accountSectionListRenderer": {
                                    "contents": [{
                                        "accountItemSectionRenderer": {
                                            "contents": [
                                                {
                                                    "accountItemRenderer": {
                                                        "accountName": { "runs": [{ "text": "Primary User" }] },
                                                        "channelHandle": { "runs": [{ "text": "@primaryuser" }] },
                                                        "hasChannel": true,
                                                        "isSelected": true,
                                                        "serviceEndpoint": {
                                                            "selectActiveIdentityEndpoint": {
                                                                "supportedTokens": [
                                                                    { "accountSigninStatusToken": { "isSignedIn": true } }
                                                                ]
                                                            }
                                                        }
                                                    }
                                                },
                                                {
                                                    "accountItemRenderer": {
                                                        "accountName": { "runs": [{ "text": "Brand Music" }] },
                                                        "channelHandle": { "runs": [{ "text": "@MyBrand" }] },
                                                        "hasChannel": true,
                                                        "isSelected": false,
                                                        "serviceEndpoint": {
                                                            "selectActiveIdentityEndpoint": {
                                                                "supportedTokens": [
                                                                    { "pageIdToken": { "pageId": "109876543210987654321" } }
                                                                ]
                                                            }
                                                        }
                                                    }
                                                },
                                                {
                                                    "accountItemRenderer": {
                                                        "accountName": { "runs": [{ "text": "Alt Profile" }] },
                                                        "hasChannel": false,
                                                        "isSelected": false,
                                                        "serviceEndpoint": {
                                                            "selectActiveIdentityEndpoint": {
                                                                "supportedTokens": [
                                                                    { "delegatedSessionId": "11223344556677889900" }
                                                                ]
                                                            }
                                                        }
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
        });

        let brand_account_info = json!({
            "actions": [{
                "openPopupAction": {
                    "popup": {
                        "multiPageMenuRenderer": {
                            "header": {
                                "activeAccountHeaderRenderer": {
                                    "accountName": { "runs": [{ "text": "Brand Music" }] },
                                    "channelHandle": { "runs": [{ "text": "@MyBrand" }] }
                                }
                            }
                        }
                    }
                }
            }]
        });

        let primary_account_info = json!({
            "actions": [{
                "openPopupAction": {
                    "popup": {
                        "multiPageMenuRenderer": {
                            "header": {
                                "activeAccountHeaderRenderer": {
                                    "accountName": { "runs": [{ "text": "Primary User" }] },
                                    "channelHandle": { "runs": [{ "text": "@primaryuser" }] }
                                }
                            }
                        }
                    }
                }
            }]
        });

        let transport = MockTransport::with_posts(vec![
            HttpResponse {
                status: 200,
                body: accounts_body.to_string(),
            },
            HttpResponse {
                status: 200,
                body: brand_account_info.to_string(),
            },
            HttpResponse {
                status: 200,
                body: primary_account_info.to_string(),
            },
        ]);
        let client = YtmClient::with_transport(transport, &cache_dir, Duration::ZERO);

        assert!(client.list_account_channels().expect("anon").is_empty());

        let netscape = ".youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tSAPI_VAL\n.youtube.com\tTRUE\t/\tTRUE\t0\tLOGIN_INFO\tLOGIN_VAL\n";
        client.set_auth_cookies(AuthCookies::from_netscape_text(netscape));

        let channels = client.list_account_channels().expect("channels");
        assert_eq!(channels.len(), 3);
        assert_eq!(channels[0].name, "Primary User");
        assert_eq!(channels[0].page_id, None);
        assert!(channels[0].is_selected);
        assert!(channels[0].has_channel);

        assert_eq!(channels[1].name, "Brand Music");
        assert_eq!(channels[1].handle.as_deref(), Some("@MyBrand"));
        assert_eq!(
            channels[1].page_id.as_deref(),
            Some("109876543210987654321")
        );
        assert!(!channels[1].is_selected);

        assert_eq!(channels[2].name, "Alt Profile");
        assert!(!channels[2].has_channel);
        assert_eq!(channels[2].page_id.as_deref(), Some("11223344556677889900"));

        client.set_page_id(Some("109876543210987654321".to_string()));
        let brand_acc = client
            .get_account_info()
            .expect("brand acc")
            .expect("some brand acc");
        assert_eq!(brand_acc.name.as_deref(), Some("Brand Music"));

        client.set_page_id(None);
        let primary_acc = client
            .get_account_info()
            .expect("primary acc")
            .expect("some primary acc");
        assert_eq!(primary_acc.name.as_deref(), Some("Primary User"));

        let captured = client.transport.captured();
        assert_eq!(captured.len(), 3);
        let brand_req = &captured[1];
        assert!(
            brand_req
                .headers
                .iter()
                .any(|(k, v)| k == "X-Goog-PageId" && v == "109876543210987654321")
        );
        let brand_body: Value = serde_json::from_str(&brand_req.body).expect("json");
        assert_eq!(
            brand_body["context"]["user"]["onBehalfOfUser"].as_str(),
            Some("109876543210987654321")
        );

        let primary_req = &captured[2];
        assert!(
            !primary_req
                .headers
                .iter()
                .any(|(k, _)| k == "X-Goog-PageId")
        );
        let primary_body: Value = serde_json::from_str(&primary_req.body).expect("json");
        assert!(primary_body["context"].get("user").is_none());

        let _ = fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn radio_retries_anonymously_when_authenticated_request_returns_401() {
        let cache_dir = temp_cache_dir("radio_401_fallback");
        let radio_ok = json!({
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
                                                            "playlistPanelVideoRenderer": {
                                                                "videoId": "seed1111111",
                                                                "title": { "runs": [{ "text": "Seed Track" }] },
                                                                "longBylineText": { "runs": [{ "text": "Artist A" }] },
                                                                "lengthText": { "runs": [{ "text": "3:00" }] }
                                                            }
                                                        },
                                                        {
                                                            "playlistPanelVideoRenderer": {
                                                                "videoId": "next2222222",
                                                                "title": { "runs": [{ "text": "Next Track" }] },
                                                                "longBylineText": { "runs": [{ "text": "Artist B" }] },
                                                                "lengthText": { "runs": [{ "text": "3:30" }] }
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
        let transport = MockTransport::with_posts(vec![
            HttpResponse {
                status: 401,
                body: r#"{"error":{"code":401,"message":"Request is missing required authentication credential."}}"#.to_string(),
            },
            HttpResponse {
                status: 200,
                body: radio_ok.to_string(),
            },
        ]);
        let client = YtmClient::with_transport(transport, &cache_dir, Duration::ZERO);
        let netscape = ".youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tSAPI_VAL\n.youtube.com\tTRUE\t/\tTRUE\t0\t__Secure-3PAPISID\tSAPI3_VAL\n.youtube.com\tTRUE\t/\tTRUE\t0\tLOGIN_INFO\tLOGIN_VAL\n";
        client.set_auth_cookies(AuthCookies::from_netscape_text(netscape));
        client.set_page_id(Some("12345678901234567890".to_string()));

        let tracks = client
            .get_radio_queue(&TrackId("seed1111111".to_string()))
            .expect("radio should succeed after anon retry");
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[1].id.0, "next2222222");

        let captured = client.transport.captured();
        assert_eq!(captured.len(), 2);
        assert!(captured[0].headers.iter().any(|(k, v)| k == "Authorization"
            && v.contains("SAPISIDHASH ")
            && v.contains("SAPISID3PHASH ")));
        assert!(
            captured[0]
                .headers
                .iter()
                .any(|(k, _)| k == "X-Goog-PageId")
        );
        assert!(!captured[1].headers.iter().any(|(k, _)| k == "Cookie"));
        assert!(
            !captured[1]
                .headers
                .iter()
                .any(|(k, _)| k == "Authorization")
        );
        assert!(
            !captured[1]
                .headers
                .iter()
                .any(|(k, _)| k == "X-Goog-PageId")
        );
        let retry_body: Value = serde_json::from_str(&captured[1].body).expect("retry json");
        assert!(retry_body["context"].get("user").is_none());

        let _ = fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn authenticated_endpoint_maps_http_401_to_auth_required() {
        let cache_dir = temp_cache_dir("auth_401_no_retry");
        let transport = MockTransport::with_posts(vec![HttpResponse {
            status: 401,
            body: r#"{"error":{"code":401,"message":"Unauthorized"}}"#.to_string(),
        }]);
        let client = YtmClient::with_transport(transport, &cache_dir, Duration::ZERO);
        let netscape = ".youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tSAPI_VAL\n";
        client.set_auth_cookies(AuthCookies::from_netscape_text(netscape));

        let err = client.get_account_info().expect_err("should fail with 401");
        assert!(matches!(err, SourceError::AuthRequired), "got {err:?}");
        assert_eq!(client.transport.captured().len(), 1);

        let _ = fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn parse_artist_detail_extracts_audience_mix_top_playlist_videos_and_library() {
        let body = json!({
            "header": {
                "musicVisualHeaderRenderer": {
                    "title": { "runs": [{ "text": "Test Artist" }] },
                    "monthlyListenerCount": { "runs": [{ "text": "1,2 Tr người nghe hằng tháng" }] },
                    "subscriptionButton": {
                        "subscribeButtonRenderer": {
                            "subscriberCountText": { "runs": [] },
                            "shortSubscriberCountText": { "runs": [{ "text": "450 N" }] },
                            "subscribed": true,
                            "channelId": "UC_TEST_ARTIST"
                        }
                    },
                    "startRadioButton": {
                        "buttonRenderer": {
                            "navigationEndpoint": {
                                "watchEndpoint": {
                                    "playlistId": "RDEM_TEST_MIX"
                                }
                            }
                        }
                    }
                }
            },
            "contents": {
                "singleColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [
                                        {
                                            "musicShelfRenderer": {
                                                "title": { "runs": [{ "text": "Bài hát hàng đầu" }] },
                                                "bottomEndpoint": {
                                                    "browseEndpoint": {
                                                        "browseId": "VLOLAK5uy_TOP_SONGS"
                                                    }
                                                },
                                                "contents": [{
                                                    "musicResponsiveListItemRenderer": {
                                                        "flexColumns": [{
                                                            "musicResponsiveListItemFlexColumnRenderer": {
                                                                "text": { "runs": [{ "text": "Hit One" }] }
                                                            }
                                                        }],
                                                        "playlistItemData": { "videoId": "VID_TOP_1" }
                                                    }
                                                }]
                                            }
                                        },
                                        {
                                            "musicCarouselShelfRenderer": {
                                                "header": {
                                                    "musicCarouselShelfBasicHeaderRenderer": {
                                                        "title": { "runs": [{ "text": "Video" }] }
                                                    }
                                                },
                                                "contents": [{
                                                    "musicTwoRowItemRenderer": {
                                                        "title": { "runs": [{ "text": "Official MV" }] },
                                                        "subtitle": { "runs": [{ "text": "Test Artist • 3:45" }] },
                                                        "navigationEndpoint": {
                                                            "watchEndpoint": {
                                                                "videoId": "VID_MV_1",
                                                                "watchEndpointMusicSupportedConfigs": {
                                                                    "watchEndpointMusicConfig": {
                                                                        "musicVideoType": "MUSIC_VIDEO_TYPE_OMV"
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }
                                                }]
                                            }
                                        },
                                        {
                                            "musicCarouselShelfRenderer": {
                                                "header": {
                                                    "musicCarouselShelfBasicHeaderRenderer": {
                                                        "title": { "runs": [{ "text": "Từ thư viện của bạn" }] },
                                                        "moreContentButton": {
                                                            "buttonRenderer": {
                                                                "navigationEndpoint": {
                                                                    "browseEndpoint": {
                                                                        "browseId": "FEmusic_library_privately_owned_artist_detail"
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }
                                                },
                                                "contents": [{
                                                    "musicTwoRowItemRenderer": {
                                                        "title": { "runs": [{ "text": "Saved Track" }] },
                                                        "navigationEndpoint": {
                                                            "watchEndpoint": {
                                                                "videoId": "VID_LIB_1"
                                                            }
                                                        }
                                                    }
                                                }]
                                            }
                                        },
                                        {
                                            "musicCarouselShelfRenderer": {
                                                "header": {
                                                    "musicCarouselShelfBasicHeaderRenderer": {
                                                        "title": { "runs": [{ "text": "Albums" }] }
                                                    }
                                                },
                                                "contents": [{
                                                    "musicTwoRowItemRenderer": {
                                                        "title": { "runs": [{ "text": "Debut LP" }] },
                                                        "subtitle": { "runs": [{ "text": "2024" }] },
                                                        "navigationEndpoint": {
                                                            "browseEndpoint": { "browseId": "MPREb_LP1" }
                                                        }
                                                    }
                                                }]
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

        let detail = parse_artist_detail("UC_TEST_ARTIST", &body).expect("artist detail");
        assert_eq!(detail.name, "Test Artist");
        assert_eq!(detail.subscribers.as_deref(), Some("450 N"));
        assert_eq!(
            detail.extras.monthly_audience.as_deref(),
            Some("1,2 Tr người nghe hằng tháng")
        );
        assert_eq!(detail.extras.mix.as_deref(), Some("RDEM_TEST_MIX"));
        assert_eq!(
            detail.extras.top_playlist.as_deref(),
            Some("OLAK5uy_TOP_SONGS")
        );
        assert_eq!(detail.top_tracks.len(), 1);
        assert_eq!(detail.top_tracks[0].id.0, "VID_TOP_1");
        assert_eq!(detail.top_tracks[0].artists, vec!["Test Artist"]);
        assert_eq!(detail.extras.videos.len(), 1);
        assert_eq!(detail.extras.videos[0].id.0, "VID_MV_1");
        assert_eq!(detail.extras.library.len(), 1);
        assert_eq!(detail.extras.library[0].id.0, "VID_LIB_1");
        assert_eq!(detail.extras.library[0].artists, vec!["Test Artist"]);
        assert_eq!(
            detail.extras.library_list.as_deref(),
            Some("FEmusic_library_privately_owned_artist_detail")
        );
        assert_eq!(detail.albums.len(), 1);
        assert_eq!(detail.albums[0].id.0, "MPREb_LP1");
    }

    #[test]
    fn parse_artist_detail_video_carousel_detected_by_music_video_type() {
        let body = json!({
            "header": {
                "musicImmersiveHeaderRenderer": {
                    "title": { "runs": [{ "text": "Visual Act" }] }
                }
            },
            "contents": {
                "singleColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "musicCarouselShelfRenderer": {
                                            "header": {
                                                "musicCarouselShelfBasicHeaderRenderer": {
                                                    "title": { "runs": [{ "text": "Clips" }] }
                                                }
                                            },
                                            "contents": [{
                                                "musicTwoRowItemRenderer": {
                                                    "title": { "runs": [{ "text": "Live Clip" }] },
                                                    "navigationEndpoint": {
                                                        "watchEndpoint": {
                                                            "videoId": "VID_CLIP_1",
                                                            "watchEndpointMusicSupportedConfigs": {
                                                                "watchEndpointMusicConfig": {
                                                                    "musicVideoType": "MUSIC_VIDEO_TYPE_UGC"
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
                    }]
                }
            }
        });

        let detail = parse_artist_detail("UC_VISUAL", &body).expect("artist detail");
        assert_eq!(detail.extras.videos.len(), 1);
        assert_eq!(detail.extras.videos[0].id.0, "VID_CLIP_1");
        assert!(detail.top_tracks.is_empty());
    }

    #[test]
    fn legacy_artist_detail_json_deserializes_with_default_new_extras() {
        let legacy = json!({
            "id": "UC_OLD",
            "name": "Legacy Artist",
            "description": null,
            "subscribers": "10K subscribers",
            "thumbnails": [],
            "top_tracks": [],
            "albums": [],
            "extras": {
                "subscribed": false,
                "channel_id": "UC_OLD",
                "singles": [],
                "similar_artists": [],
                "playlists": [],
                "albums_browse": null,
                "singles_browse": null
            }
        });

        let detail: ArtistDetail = serde_json::from_value(legacy).expect("legacy json");
        assert_eq!(detail.extras.monthly_audience, None);
        assert_eq!(detail.extras.mix, None);
        assert_eq!(detail.extras.top_playlist, None);
        assert!(detail.extras.videos.is_empty());
        assert!(detail.extras.library.is_empty());
        assert_eq!(detail.extras.library_list, None);
    }

    #[test]
    fn get_playlist_normalizes_cached_id_between_bare_and_vl_prefix() {
        let body = json!({
            "header": {
                "musicDetailHeaderRenderer": {
                    "title": { "runs": [{ "text": "Transferred Mix" }] }
                }
            },
            "contents": {
                "twoColumnBrowseResultsRenderer": {
                    "secondaryContents": {
                        "sectionListRenderer": {
                            "contents": [{
                                "musicPlaylistShelfRenderer": {
                                    "contents": [{
                                        "musicResponsiveListItemRenderer": {
                                            "playlistItemData": { "videoId": "VID_PL_1" },
                                            "flexColumns": [{
                                                "musicResponsiveListItemFlexColumnRenderer": {
                                                    "text": { "runs": [{ "text": "Track One" }] }
                                                }
                                            }]
                                        }
                                    }]
                                }
                            }]
                        }
                    }
                }
            }
        });
        let cache_dir = temp_cache_dir("ytm-playlist-cache-id");
        let transport = MockTransport::with_posts(vec![HttpResponse {
            status: 200,
            body: body.to_string(),
        }]);
        let client = YtmClient::with_transport(transport, &cache_dir, Duration::ZERO);

        let bare = client
            .get_playlist(&PlaylistId("PL123".to_string()))
            .expect("bare playlist");
        assert_eq!(bare.id.0, "PL123");
        assert_eq!(bare.tracks.len(), 1);

        let prefixed = client
            .get_playlist(&PlaylistId("VLPL123".to_string()))
            .expect("vl-prefixed playlist from cache");
        assert_eq!(prefixed.id.0, "VLPL123");
        assert_eq!(prefixed.tracks.len(), 1);
        assert_eq!(client.transport.captured.lock().expect("lock").len(), 1);

        let _ = fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn set_cookie_rotation_updates_next_request_and_notifies_hook() {
        use crate::http::HttpFullResponse;

        struct RotatingTransport {
            responses: Mutex<VecDeque<HttpFullResponse>>,
            headers: Mutex<Vec<Vec<(String, String)>>>,
        }

        impl HttpTransport for RotatingTransport {
            fn post_json(
                &self,
                _url: &str,
                _headers: &[(&str, &str)],
                _body: &str,
            ) -> Result<HttpResponse, SourceError> {
                Err(SourceError::Http("unused".to_string()))
            }

            fn get_bytes(
                &self,
                _url: &str,
                _headers: &[(&str, &str)],
            ) -> Result<HttpBytesResponse, SourceError> {
                Err(SourceError::Http("unused".to_string()))
            }

            fn send_request(
                &self,
                _method: &str,
                _url: &str,
                headers: &[(&str, &str)],
                _body: Option<&[u8]>,
                _disable_auto_cookies: bool,
            ) -> Result<HttpFullResponse, SourceError> {
                self.headers.lock().expect("lock").push(
                    headers
                        .iter()
                        .map(|(k, v)| (k.to_string(), v.to_string()))
                        .collect(),
                );
                self.responses
                    .lock()
                    .expect("lock")
                    .pop_front()
                    .ok_or_else(|| SourceError::Http("no mock response".to_string()))
            }
        }

        let cache_dir = temp_cache_dir("ytm-cookie-rotate");
        let transport = RotatingTransport {
            responses: Mutex::new(VecDeque::from(vec![
                HttpFullResponse {
                    status: 200,
                    bytes: br#"{}"#.to_vec(),
                    set_cookies: vec![
                        "__Secure-1PSIDTS=rotated_ts; Domain=.youtube.com; Path=/; Secure"
                            .to_string(),
                    ],
                },
                HttpFullResponse {
                    status: 200,
                    bytes: br#"{}"#.to_vec(),
                    set_cookies: Vec::new(),
                },
            ])),
            headers: Mutex::new(Vec::new()),
        };
        let client = YtmClient::with_transport(transport, &cache_dir, Duration::ZERO);
        let netscape = "\
.youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tS0
.youtube.com\tTRUE\t/\tTRUE\t0\t__Secure-1PSIDTS\tinitial_ts
";
        client.set_auth_cookies(AuthCookies::from_netscape_text(netscape));
        let hook_seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let hook_c = hook_seen.clone();
        client.set_cookie_rotate_hook(Some(Arc::new(move |cookies| {
            hook_c.lock().expect("lock").extend_from_slice(cookies);
        })));

        let _ = client.post_innertube(ACCOUNT_MENU_URL, &json!({}));
        let _ = client.post_innertube(ACCOUNT_MENU_URL, &json!({}));

        assert_eq!(hook_seen.lock().expect("lock").len(), 1);
        let captured = client.transport.headers.lock().expect("lock");
        assert_eq!(captured.len(), 2);
        let second_cookie = captured[1]
            .iter()
            .find(|(k, _)| k == "Cookie")
            .map(|(_, v)| v.as_str())
            .unwrap_or("");
        assert!(second_cookie.contains("__Secure-1PSIDTS=rotated_ts"));
        assert!(!second_cookie.contains("initial_ts"));

        let _ = fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn logged_out_http_200_triggers_refresher_once_and_retries() {
        let cache_dir = temp_cache_dir("ytm-logged-out-refresh");
        let logged_out_body = json!({
            "responseContext": {
                "mainAppWebResponseContext": { "loggedOut": true }
            }
        })
        .to_string();
        let signed_in_body = json!({
            "actions": [{
                "openPopupAction": {
                    "popup": {
                        "multiPageMenuRenderer": {
                            "header": {
                                "activeAccountHeaderRenderer": {
                                    "accountName": { "runs": [{ "text": "Refreshed User" }] }
                                }
                            }
                        }
                    }
                }
            }]
        })
        .to_string();

        // Case 1: refresher succeeds -> retry returns account info
        let transport = MockTransport::with_posts(vec![
            HttpResponse {
                status: 200,
                body: logged_out_body.clone(),
            },
            HttpResponse {
                status: 200,
                body: signed_in_body,
            },
        ]);
        let client = Arc::new(YtmClient::with_transport(
            transport,
            &cache_dir,
            Duration::ZERO,
        ));
        let old_netscape = ".youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tOLD\n";
        let fresh_auth =
            AuthCookies::from_netscape_text(".youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tFRESH\n")
                .expect("fresh");
        client.set_auth_cookies(AuthCookies::from_netscape_text(old_netscape));
        let calls = Arc::new(AtomicU64::new(0));
        let calls_c = calls.clone();
        let client_weak = Arc::downgrade(&client);
        let fresh_c = fresh_auth.clone();
        client.set_auth_refresher(Some(Arc::new(move |_| {
            calls_c.fetch_add(1, Ordering::Relaxed);
            if let Some(c) = client_weak.upgrade() {
                c.set_auth_cookies(Some(fresh_c.clone()));
            }
            Some(fresh_c.clone())
        })));

        let info = client
            .get_account_info()
            .expect("should succeed after refresh")
            .expect("some account");
        assert_eq!(info.name.as_deref(), Some("Refreshed User"));
        assert_eq!(calls.load(Ordering::Relaxed), 1);

        // Case 2: refresher returns None -> AuthRequired
        let cache_dir2 = temp_cache_dir("ytm-logged-out-fail");
        let transport2 = MockTransport::with_posts(vec![HttpResponse {
            status: 200,
            body: logged_out_body,
        }]);
        let client2 = YtmClient::with_transport(transport2, &cache_dir2, Duration::ZERO);
        client2.set_auth_cookies(AuthCookies::from_netscape_text(old_netscape));
        client2.set_auth_refresher(Some(Arc::new(|_| None)));
        let err = client2.get_account_info().expect_err("should fail");
        assert!(matches!(err, SourceError::AuthRequired));

        let _ = fs::remove_dir_all(&cache_dir);
        let _ = fs::remove_dir_all(&cache_dir2);
    }

    fn make_playlist_item(index: usize) -> Value {
        json!({
            "musicResponsiveListItemRenderer": {
                "playlistItemData": {
                    "videoId": format!("VID_{index:04}"),
                    "playlistSetVideoId": format!("SET_{index:04}")
                },
                "flexColumns": [
                    {
                        "musicResponsiveListItemFlexColumnRenderer": {
                            "text": { "runs": [{ "text": format!("Track {index}") }] }
                        }
                    },
                    {
                        "musicResponsiveListItemFlexColumnRenderer": {
                            "text": { "runs": [{ "text": format!("Artist {index}") }] }
                        }
                    }
                ]
            }
        })
    }

    #[test]
    fn get_playlist_paginates_past_100_tracks_and_caches_complete_list() {
        let mut page1_contents: Vec<Value> = (0..100).map(make_playlist_item).collect();
        page1_contents.push(json!({
            "continuationItemRenderer": {
                "continuationEndpoint": {
                    "continuationCommand": { "token": "TOK_PAGE_2" }
                }
            }
        }));
        let page1 = json!({
            "header": {
                "musicDetailHeaderRenderer": {
                    "title": { "runs": [{ "text": "Big Playlist" }] }
                }
            },
            "contents": {
                "twoColumnBrowseResultsRenderer": {
                    "secondaryContents": {
                        "sectionListRenderer": {
                            "contents": [{ "musicPlaylistShelfRenderer": { "contents": page1_contents } }],
                            "continuations": [{
                                "nextContinuationData": { "continuation": "DECOY_SUGGESTIONS_TOKEN" }
                            }]
                        }
                    }
                }
            }
        });

        let mut page2_items: Vec<Value> = (100..200).map(make_playlist_item).collect();
        page2_items.push(json!({
            "continuationItemRenderer": {
                "continuationEndpoint": {
                    "continuationCommand": { "token": "TOK_PAGE_3" }
                }
            }
        }));
        let page2 = json!({
            "onResponseReceivedActions": [{
                "appendContinuationItemsAction": {
                    "continuationItems": page2_items
                }
            }]
        });

        let page3_items: Vec<Value> = (200..250).map(make_playlist_item).collect();
        let page3 = json!({
            "continuationContents": {
                "musicPlaylistShelfContinuation": {
                    "contents": page3_items
                }
            }
        });

        let cache_dir = temp_cache_dir("ytm-playlist-paginate-250");
        let transport = MockTransport::with_posts(vec![
            HttpResponse {
                status: 200,
                body: page1.to_string(),
            },
            HttpResponse {
                status: 200,
                body: page2.to_string(),
            },
            HttpResponse {
                status: 200,
                body: page3.to_string(),
            },
        ]);
        let client = YtmClient::with_transport(transport, &cache_dir, Duration::ZERO);
        let pid = PlaylistId("PL_BIG".to_string());

        let full = client.get_playlist(&pid).expect("full playlist");
        assert_eq!(full.tracks.len(), 250);
        assert_eq!(full.set_video_ids.len(), 250);
        assert_eq!(full.tracks[0].id.0, "VID_0000");
        assert_eq!(full.tracks[100].id.0, "VID_0100");
        assert_eq!(full.tracks[249].id.0, "VID_0249");
        assert_eq!(full.continuation, None);
        assert_eq!(client.network_requests(), 3);

        // Second call must hit the v2 disk cache with zero extra requests.
        let cached = client.get_playlist(&pid).expect("cached playlist");
        assert_eq!(cached.tracks.len(), 250);
        assert_eq!(client.network_requests(), 3);

        let _ = fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn get_liked_songs_paginates_past_100_tracks() {
        let mut page1_contents: Vec<Value> = (0..100).map(make_playlist_item).collect();
        page1_contents.push(json!({
            "continuationItemRenderer": {
                "continuationEndpoint": {
                    "continuationCommand": { "token": "LM_PAGE_2" }
                }
            }
        }));
        let page1 = json!({
            "header": {
                "musicDetailHeaderRenderer": {
                    "title": { "runs": [{ "text": "Liked Songs" }] }
                }
            },
            "contents": {
                "singleColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{ "musicPlaylistShelfRenderer": { "contents": page1_contents } }]
                                }
                            }
                        }
                    }]
                }
            }
        });
        let page2_items: Vec<Value> = (100..135).map(make_playlist_item).collect();
        let page2 = json!({
            "onResponseReceivedActions": [{
                "appendContinuationItemsAction": {
                    "continuationItems": page2_items
                }
            }]
        });

        let cache_dir = temp_cache_dir("ytm-liked-paginate-135");
        let transport = MockTransport::with_posts(vec![
            HttpResponse {
                status: 200,
                body: page1.to_string(),
            },
            HttpResponse {
                status: 200,
                body: page2.to_string(),
            },
        ]);
        let client = YtmClient::with_transport(transport, &cache_dir, Duration::ZERO);
        client.set_auth_cookies(AuthCookies::from_netscape_text(
            ".youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tTEST_SAPISID\n",
        ));

        let liked = client.get_liked_songs().expect("liked songs full");
        assert_eq!(liked.id.0, "LM");
        assert_eq!(liked.tracks.len(), 135);
        assert_eq!(liked.tracks[134].id.0, "VID_0134");
        assert_eq!(liked.continuation, None);
        assert_eq!(client.network_requests(), 2);

        let _ = fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn short_playlist_ignores_outer_section_list_suggestions_continuation() {
        let items: Vec<Value> = (0..15).map(make_playlist_item).collect();
        let page1 = json!({
            "header": {
                "musicDetailHeaderRenderer": {
                    "title": { "runs": [{ "text": "Short List" }] }
                }
            },
            "contents": {
                "sectionListRenderer": {
                    "contents": [{ "musicPlaylistShelfRenderer": { "contents": items } }],
                    "continuations": [{
                        "nextContinuationData": { "continuation": "DECOY_SUGGESTIONS_TOKEN" }
                    }]
                }
            }
        });
        let cache_dir = temp_cache_dir("ytm-playlist-short-decoy");
        let transport = MockTransport::with_posts(vec![HttpResponse {
            status: 200,
            body: page1.to_string(),
        }]);
        let client = YtmClient::with_transport(transport, &cache_dir, Duration::ZERO);
        let detail = client
            .get_playlist_first_page(&PlaylistId("PL_SHORT".to_string()))
            .expect("short playlist");
        assert_eq!(detail.tracks.len(), 15);
        assert_eq!(detail.continuation, None);
        assert_eq!(client.network_requests(), 1);

        let _ = fs::remove_dir_all(&cache_dir);
    }
}
