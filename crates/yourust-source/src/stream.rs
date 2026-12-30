//! Direct YouTube InnerTube `/youtubei/v1/player` stream URL extraction without spawning `yt-dlp`.

use crate::auth::AuthCookies;
use crate::http::HttpTransport;
use crate::js_solver::{self, JsSolver, PlayerJsMeta, SolveRequest};
use crate::rate_limit::RateLimiter;
use crate::SourceError;
use log::debug;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

type CookieRotateHook = Arc<dyn Fn(&[String]) + Send + Sync>;

const YT_PLAYER_URL: &str = "https://www.youtube.com/youtubei/v1/player?prettyPrint=false";
const YT_VISITOR_ID_URL: &str = "https://www.youtube.com/youtubei/v1/visitor_id?prettyPrint=false";
const YT_ORIGIN: &str = "https://www.youtube.com";
const YTM_PLAYER_URL: &str = "https://music.youtube.com/youtubei/v1/player?prettyPrint=false";
const YTM_ORIGIN: &str = "https://music.youtube.com";
const WEB_REMIX_CLIENT_NAME: &str = "WEB_REMIX";
const WEB_REMIX_CLIENT_ID: &str = "67";
const WEB_REMIX_CLIENT_VERSION: &str = "1.20261201.01.00";
const WEB_REMIX_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const DEFAULT_STREAM_MIN_INTERVAL: Duration = Duration::from_millis(100);
const RATE_LIMIT_COOLDOWN: Duration = Duration::from_secs(300);
const FMP4_CACHE_MAX_ENTRIES: usize = 32;
const FMP4_CACHE_TTL: Duration = Duration::from_secs(30 * 60);
/// Standard audio ceiling (~128-160 kbps) used when High Quality Audio (256 kbps) is turned off.
const STANDARD_AUDIO_MAX_BPS: u64 = 170_000;

/// Media playback flavor requested from InnerTube `/player`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamMediaKind {
    Audio,
    Video,
}

/// Direct playable stream metadata extracted from InnerTube `/youtubei/v1/player`.
#[derive(Debug, Clone, PartialEq)]
pub struct DirectStream {
    pub video_id: String,
    pub stream_url: String,
    pub audio_url: Option<String>,
    pub user_agent: String,
    pub duration_secs: Option<f64>,
    pub expires_in_secs: Option<u64>,
    pub client_name: &'static str,
    pub is_hls: bool,
    pub itag: Option<u32>,
    pub bitrate: Option<u64>,
}

/// Fragmented MP4 H.264 stream metadata (`moov` init + `sidx` byte ranges) for native DASH playback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoFmp4Stream {
    pub url: String,
    pub width: u32,
    pub height: u32,
    pub init_end: u64,
    pub index: (u64, u64),
    pub user_agent: String,
    pub client_name: &'static str,
    pub itag: Option<u32>,
}

/// Fragmented MP4 AAC audio stream metadata (`moov` init + `sidx` byte ranges) for native DASH playback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioFmp4Stream {
    pub url: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub bitrate: u64,
    pub duration_ms: Option<u64>,
    pub init_end: u64,
    pub index: (u64, u64),
    pub user_agent: String,
    pub client_name: &'static str,
    pub itag: Option<u32>,
}

/// Playable video stream resolution result: chunked fMP4 H.264 or a direct/HLS stream fallback.
#[derive(Debug, Clone, PartialEq)]
pub enum ResolvedVideo {
    Fmp4(VideoFmp4Stream),
    Direct(DirectStream),
}

#[derive(Clone, Copy)]
struct InnerTubeClientProfile {
    client_name: &'static str,
    client_id_header: &'static str,
    client_version: &'static str,
    user_agent: &'static str,
    device_make: &'static str,
    device_model: &'static str,
    os_name: &'static str,
    os_version: &'static str,
    android_sdk_version: Option<u32>,
    prefer_hls_manifest: bool,
    needs_visitor_data: bool,
}

const CLIENT_PROFILES: [InnerTubeClientProfile; 4] = [
    InnerTubeClientProfile {
        client_name: "VISIONOS",
        client_id_header: "101",
        client_version: "1.02",
        user_agent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15",
        device_make: "Apple",
        device_model: "RealityDevice17,1",
        os_name: "visionOS",
        os_version: "26.5.23O471",
        android_sdk_version: None,
        prefer_hls_manifest: false,
        needs_visitor_data: true,
    },
    InnerTubeClientProfile {
        client_name: "IOS_PRODUCER",
        client_id_header: "92",
        client_version: "0.147.945",
        user_agent: "com.google.ios.youtubeproducer/0.147.945 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)",
        device_make: "Apple",
        device_model: "iPhone16,2",
        os_name: "iPhone",
        os_version: "18.3.2.22D82",
        android_sdk_version: None,
        prefer_hls_manifest: false,
        needs_visitor_data: true,
    },
    InnerTubeClientProfile {
        client_name: "IOS",
        client_id_header: "5",
        client_version: "20.10.4",
        user_agent: "com.google.ios.youtube/20.10.4 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)",
        device_make: "Apple",
        device_model: "iPhone16,2",
        os_name: "iPhone",
        os_version: "18.3.2.22D82",
        android_sdk_version: None,
        prefer_hls_manifest: false,
        needs_visitor_data: false,
    },
    InnerTubeClientProfile {
        client_name: "ANDROID_VR",
        client_id_header: "28",
        client_version: "1.62.27",
        user_agent: "com.google.android.apps.youtube.vr.oculus/1.62.27 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip",
        device_make: "Oculus",
        device_model: "Quest 3",
        os_name: "Android",
        os_version: "12L",
        android_sdk_version: Some(32),
        prefer_hls_manifest: false,
        needs_visitor_data: false,
    },
];

impl InnerTubeClientProfile {
    fn payload(&self, video_id: &str, visitor_data: Option<&str>) -> Value {
        let mut client = json!({
            "clientName": self.client_name,
            "clientVersion": self.client_version,
            "deviceMake": self.device_make,
            "deviceModel": self.device_model,
            "osName": self.os_name,
            "osVersion": self.os_version,
            "hl": "en",
            "gl": "US",
        });
        if let Some(obj) = client.as_object_mut() {
            if let Some(sdk) = self.android_sdk_version {
                obj.insert("androidSdkVersion".to_string(), json!(sdk));
            }
            if self.needs_visitor_data {
                obj.insert("userAgent".to_string(), json!(self.user_agent));
                obj.insert("timeZone".to_string(), json!("UTC"));
                obj.insert("utcOffsetMinutes".to_string(), json!(0));
                if let Some(vd) = visitor_data {
                    obj.insert("visitorData".to_string(), json!(vd));
                }
            }
        }
        let mut root = json!({
            "context": { "client": client },
            "videoId": video_id,
            "contentCheckOk": true,
            "racyCheckOk": true,
        });
        if self.needs_visitor_data {
            if let Some(obj) = root.as_object_mut() {
                obj.insert(
                    "playbackContext".to_string(),
                    json!({
                        "contentPlaybackContext": {
                            "html5Preference": "HTML5_PREF_WANTS"
                        }
                    }),
                );
            }
        }
        root
    }
}

type CachedFmp4List = (Instant, Vec<(u32, VideoFmp4Stream)>);
type CachedAudioFmp4List = (Instant, Vec<(bool, AudioFmp4Stream)>);
type DecipheredWebRemixAudio = (Vec<(bool, AudioFmp4Stream)>, Vec<FormatCandidate>);

/// Direct InnerTube `/youtubei/v1/player` client using a pluggable [`HttpTransport`].
pub struct InnerTubeStreamClient<T: HttpTransport> {
    transport: T,
    limiter: RateLimiter,
    rate_limited_until: Mutex<Option<Instant>>,
    visitor_data: Mutex<Option<String>>,
    fmp4_cache: Mutex<HashMap<String, CachedFmp4List>>,
    audio_fmp4_cache: Mutex<HashMap<String, CachedAudioFmp4List>>,
    high_quality: AtomicBool,
    auth: RwLock<Option<AuthCookies>>,
    page_id: RwLock<Option<String>>,
    js_solver: JsSolver,
    auth_stream_rejected: AtomicBool,
    visionos_audio_throttled: AtomicBool,
    visionos_video_throttled: AtomicBool,
    on_cookie_rotate: RwLock<Option<CookieRotateHook>>,
}

impl Default for InnerTubeStreamClient<crate::http::DefaultHttpTransport> {
    fn default() -> Self {
        Self::new()
    }
}

impl InnerTubeStreamClient<crate::http::DefaultHttpTransport> {
    /// Creates a production stream client backed by the platform default HTTP transport.
    pub fn new() -> Self {
        Self::with_transport(
            crate::http::DefaultHttpTransport::new(),
            DEFAULT_STREAM_MIN_INTERVAL,
        )
    }
}

impl<T: HttpTransport> InnerTubeStreamClient<T> {
    /// Creates a stream client with a custom transport and rate-limit interval.
    pub fn with_transport(transport: T, min_interval: Duration) -> Self {
        Self {
            transport,
            limiter: RateLimiter::new(min_interval),
            rate_limited_until: Mutex::new(None),
            visitor_data: Mutex::new(None),
            fmp4_cache: Mutex::new(HashMap::new()),
            audio_fmp4_cache: Mutex::new(HashMap::new()),
            high_quality: AtomicBool::new(true),
            auth: RwLock::new(None),
            page_id: RwLock::new(None),
            js_solver: JsSolver::default(),
            auth_stream_rejected: AtomicBool::new(false),
            visionos_audio_throttled: AtomicBool::new(false),
            visionos_video_throttled: AtomicBool::new(false),
            on_cookie_rotate: RwLock::new(None),
        }
    }

    /// Registers a hook invoked when `WEB_REMIX` player responses rotate `Set-Cookie` headers.
    pub fn set_cookie_rotate_hook(&self, hook: Option<CookieRotateHook>) {
        let mut guard = self
            .on_cookie_rotate
            .write()
            .unwrap_or_else(|p| p.into_inner());
        *guard = hook;
    }

    /// Merges rotated `Set-Cookie` headers into this client's `AuthCookies` without clearing caches.
    pub fn update_rotated_cookies(&self, set_cookies: &[String]) -> Option<AuthCookies> {
        if set_cookies.is_empty() {
            return None;
        }
        let updated = {
            let mut guard = self.auth.write().unwrap_or_else(|p| p.into_inner());
            let current = guard.as_ref()?;
            let next = current.apply_set_cookies(set_cookies)?;
            *guard = Some(next.clone());
            next
        };
        self.auth_stream_rejected.store(false, Ordering::Relaxed);
        let hook = self
            .on_cookie_rotate
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        if let Some(cb) = hook {
            cb(set_cookies);
        }
        Some(updated)
    }

    /// Configures the disk directory used to cache compiled QuickJS player bytecode.
    pub fn set_js_cache_dir(&self, cache_dir: Option<PathBuf>) {
        self.js_solver.set_cache_dir(cache_dir);
    }

    /// Invalidates cached player JS discovery metadata (e.g. after a `WEB_REMIX` HTTP 403).
    pub fn invalidate_js_solver(&self) {
        self.js_solver.invalidate();
    }

    /// Updates or clears the delegated Brand Account `pageId` (`X-Goog-PageId` / `onBehalfOfUser`).
    pub fn set_page_id(&self, page_id: Option<String>) {
        let clean = page_id
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let mut guard = self.page_id.write().unwrap_or_else(|p| p.into_inner());
        if *guard != clean {
            *guard = clean;
            self.auth_stream_rejected.store(false, Ordering::Relaxed);
            self.audio_fmp4_cache
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clear();
        }
    }

    /// Returns the active delegated Brand Account `pageId`, if any.
    pub fn page_id(&self) -> Option<String> {
        self.page_id
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Configures whether audio resolution prefers 256 kbps Premium streams over ~128 kbps standard streams.
    pub fn set_high_quality(&self, high_quality: bool) {
        let prev = self.high_quality.swap(high_quality, Ordering::Relaxed);
        if prev != high_quality {
            self.audio_fmp4_cache
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clear();
        }
    }

    /// Returns whether high quality audio (256 kbps when available) is enabled.
    pub fn high_quality(&self) -> bool {
        self.high_quality.load(Ordering::Relaxed)
    }

    /// Updates or clears authenticated YouTube cookies used when resolving Premium audio streams.
    pub fn set_auth_cookies(&self, auth: Option<AuthCookies>) {
        let mut guard = self.auth.write().unwrap_or_else(|p| p.into_inner());
        *guard = auth;
        self.auth_stream_rejected.store(false, Ordering::Relaxed);
        self.visionos_audio_throttled
            .store(false, Ordering::Relaxed);
        self.visionos_video_throttled
            .store(false, Ordering::Relaxed);
        self.audio_fmp4_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
    }

    /// Marks authenticated InnerTube audio `/player` requests as rejected/non-Premium so subsequent
    /// resolves omit web cookies and avoid cookie-tainted `googlevideo.com` 403 URLs.
    pub fn mark_auth_stream_rejected(&self) {
        self.auth_stream_rejected.store(true, Ordering::Relaxed);
        self.audio_fmp4_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
    }

    /// Remembers that `VISIONOS` audio URLs get cut off mid-track (HTTP 403) so later
    /// resolves skip that profile and evicts its cached streams.
    pub fn mark_visionos_audio_throttled(&self) {
        self.visionos_audio_throttled.store(true, Ordering::Relaxed);
        let mut guard = self
            .audio_fmp4_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        guard.retain(|_, (_, list)| list.iter().any(|(_, s)| s.client_name != "VISIONOS"));
    }

    /// Remembers that `VISIONOS` video URLs get cut off (HTTP 403) so later resolves skip
    /// that profile and evicts its cached video streams.
    pub fn mark_visionos_video_throttled(&self) {
        self.visionos_video_throttled.store(true, Ordering::Relaxed);
        let mut guard = self.fmp4_cache.lock().unwrap_or_else(|p| p.into_inner());
        guard.retain(|_, (_, list)| list.iter().any(|(_, s)| s.client_name != "VISIONOS"));
    }

    /// Returns whether `VISIONOS` video URLs have been marked as throttled (HTTP 403).
    pub fn is_visionos_video_throttled(&self) -> bool {
        self.visionos_video_throttled.load(Ordering::Relaxed)
    }

    fn auth_snapshot(&self) -> Option<AuthCookies> {
        self.auth.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Returns total HTTP requests sent by this client so far.
    pub fn network_requests(&self) -> u64 {
        self.limiter.request_count()
    }

    fn is_rate_limited(&self) -> bool {
        let mut guard = self
            .rate_limited_until
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(until) = *guard {
            if Instant::now() < until {
                return true;
            }
            *guard = None;
        }
        false
    }

    fn mark_rate_limited(&self) {
        let mut guard = self
            .rate_limited_until
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        *guard = Some(Instant::now() + RATE_LIMIT_COOLDOWN);
    }

    fn get_or_fetch_visitor_data(&self) -> Result<Option<String>, SourceError> {
        {
            let guard = self.visitor_data.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(ref existing) = *guard {
                return Ok(Some(existing.clone()));
            }
        }

        self.limiter.acquire();
        let body = serde_json::to_string(&json!({
            "context": {
                "client": {
                    "clientName": "WEB",
                    "clientVersion": "2.20260301.01.00"
                }
            }
        }))?;
        let resp =
            match self
                .transport
                .post_json(YT_VISITOR_ID_URL, &[("Origin", YT_ORIGIN)], &body)
            {
                Ok(r) => r,
                Err(err) => {
                    debug!("InnerTube visitor_id request failed: {err}");
                    return Ok(None);
                }
            };

        if let Err(err) = check_player_http_safety(resp.status, &resp.body) {
            if matches!(
                err,
                SourceError::RateLimited | SourceError::BlockedByChallenge(_)
            ) {
                self.mark_rate_limited();
                return Err(err);
            }
            debug!("InnerTube visitor_id HTTP error: {err}");
            return Ok(None);
        }

        let parsed: Value = match serde_json::from_str(&resp.body) {
            Ok(v) => v,
            Err(err) => {
                debug!("InnerTube visitor_id JSON parse failed: {err}");
                return Ok(None);
            }
        };
        let visitor = parsed
            .get("responseContext")
            .and_then(|c| c.get("visitorData"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        if let Some(ref vd) = visitor {
            let mut guard = self.visitor_data.lock().unwrap_or_else(|p| p.into_inner());
            *guard = Some(vd.clone());
        }
        Ok(visitor)
    }

    /// Resolves a direct stream URL for `video_id` using InnerTube clients (`VISIONOS` -> `IOS_PRODUCER` -> `IOS` -> `ANDROID_VR`).
    pub fn resolve_stream(
        &self,
        video_id: &str,
        kind: StreamMediaKind,
    ) -> Result<DirectStream, SourceError> {
        self.resolve_stream_for_height(video_id, kind, 1080)
    }

    /// Resolves a direct video stream capped at `max_height` pixels (falling back cleanly to smaller/next height).
    pub fn resolve_video_stream(
        &self,
        video_id: &str,
        max_height: u32,
    ) -> Result<DirectStream, SourceError> {
        self.resolve_stream_for_height(video_id, StreamMediaKind::Video, max_height)
    }

    fn cache_fmp4_streams(
        &self,
        video_id: &str,
        root: &Value,
        client_name: &'static str,
        user_agent: &str,
    ) -> Vec<(u32, VideoFmp4Stream)> {
        let streams = extract_all_video_fmp4_from_player_response(root, client_name, user_agent);
        if streams.is_empty() {
            return streams;
        }
        let now = Instant::now();
        let mut guard = self.fmp4_cache.lock().unwrap_or_else(|p| p.into_inner());
        guard.retain(|_, (exp, _)| *exp > now);
        if guard.len() >= FMP4_CACHE_MAX_ENTRIES && !guard.contains_key(video_id) {
            if let Some(oldest_key) = guard
                .iter()
                .min_by_key(|(_, (exp, _))| *exp)
                .map(|(k, _)| k.clone())
            {
                guard.remove(&oldest_key);
            }
        }
        guard.insert(
            video_id.to_string(),
            (now + FMP4_CACHE_TTL, streams.clone()),
        );
        streams
    }

    fn cached_fmp4(&self, video_id: &str, max_height: u32) -> Option<VideoFmp4Stream> {
        let throttled = self.visionos_video_throttled.load(Ordering::Relaxed);
        let now = Instant::now();
        let mut guard = self.fmp4_cache.lock().unwrap_or_else(|p| p.into_inner());
        guard.retain(|_, (exp, _)| *exp > now);
        guard.get(video_id).and_then(|(_, streams)| {
            if throttled {
                let kept: Vec<(u32, VideoFmp4Stream)> = streams
                    .iter()
                    .filter(|(_, s)| s.client_name != "VISIONOS")
                    .cloned()
                    .collect();
                select_best_fmp4(&kept, max_height)
            } else {
                select_best_fmp4(streams, max_height)
            }
        })
    }

    fn cache_audio_fmp4_streams(
        &self,
        video_id: &str,
        root: &Value,
        client_name: &'static str,
        user_agent: &str,
    ) -> Vec<(bool, AudioFmp4Stream)> {
        let streams = extract_all_audio_fmp4_from_player_response(root, client_name, user_agent);
        if streams.is_empty() {
            return streams;
        }
        let now = Instant::now();
        let mut guard = self
            .audio_fmp4_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        guard.retain(|_, (exp, _)| *exp > now);
        if guard.len() >= FMP4_CACHE_MAX_ENTRIES && !guard.contains_key(video_id) {
            if let Some(oldest_key) = guard
                .iter()
                .min_by_key(|(_, (exp, _))| *exp)
                .map(|(k, _)| k.clone())
            {
                guard.remove(&oldest_key);
            }
        }
        guard.insert(
            video_id.to_string(),
            (now + FMP4_CACHE_TTL, streams.clone()),
        );
        streams
    }

    fn cached_audio_fmp4(&self, video_id: &str, high_quality: bool) -> Option<AudioFmp4Stream> {
        let throttled = self.visionos_audio_throttled.load(Ordering::Relaxed);
        let now = Instant::now();
        let mut guard = self
            .audio_fmp4_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        guard.retain(|_, (exp, _)| *exp > now);
        guard.get(video_id).and_then(|(_, streams)| {
            if throttled {
                let kept: Vec<(bool, AudioFmp4Stream)> = streams
                    .iter()
                    .filter(|(_, s)| s.client_name != "VISIONOS")
                    .cloned()
                    .collect();
                select_best_audio_fmp4(&kept, high_quality)
            } else {
                select_best_audio_fmp4(streams, high_quality)
            }
        })
    }

    /// Resolves a fragmented MP4 AAC (`mp4a`) audio stream with byte-range `initRange`/`indexRange`
    /// metadata via InnerTube clients, ready for chunked native decoding.
    pub fn resolve_audio_fmp4(&self, video_id: &str) -> Result<AudioFmp4Stream, SourceError> {
        let trimmed = video_id.trim();
        if trimmed.is_empty() {
            return Err(SourceError::InvalidInput(
                "video id cannot be empty".to_string(),
            ));
        }
        if self.is_rate_limited() {
            return Err(SourceError::RateLimited);
        }

        let high_quality = self.high_quality();
        if let Some(cached) = self.cached_audio_fmp4(trimmed, high_quality) {
            return Ok(cached);
        }

        let active_auth = (high_quality && !self.auth_stream_rejected.load(Ordering::Relaxed))
            .then(|| self.auth_snapshot())
            .flatten();
        let base_skip: &[&str] = if self.visionos_audio_throttled.load(Ordering::Relaxed) {
            &["VISIONOS"]
        } else {
            &[]
        };

        let mut web_remix_fallback: Option<AudioFmp4Stream> = None;
        if let Some(ref auth) = active_auth {
            match self.resolve_audio_fmp4_web_remix(trimmed, high_quality, auth) {
                Ok(stream) if stream.bitrate > STANDARD_AUDIO_MAX_BPS => {
                    return Ok(stream);
                }
                Ok(stream) => {
                    debug!(
                        "WEB_REMIX audio for {trimmed} stayed standard ({} bps); trying anonymous profile for this track without locking auth",
                        stream.bitrate
                    );
                    web_remix_fallback = Some(stream);
                }
                Err(err @ (SourceError::RateLimited | SourceError::BlockedByChallenge(_))) => {
                    return Err(err);
                }
                Err(err) => {
                    debug!(
                        "WEB_REMIX fMP4 audio resolution missed {trimmed} ({err}); falling back anonymously for this track"
                    );
                }
            }
        }

        match self.resolve_audio_fmp4_with_profiles(
            trimmed,
            high_quality,
            None,
            &CLIENT_PROFILES,
            base_skip,
        ) {
            Ok(stream) => Ok(stream),
            Err(err @ (SourceError::RateLimited | SourceError::BlockedByChallenge(_))) => Err(err),
            Err(err) => {
                if let Some(fallback) = web_remix_fallback {
                    Ok(fallback)
                } else {
                    Err(err)
                }
            }
        }
    }

    /// Re-resolves a fragmented MP4 AAC audio stream anonymously, evicting any cached entry and
    /// optionally skipping a client profile whose media URL failed (e.g. HTTP 403).
    pub fn resolve_audio_fmp4_retry(
        &self,
        video_id: &str,
        skip_client: Option<&str>,
    ) -> Result<AudioFmp4Stream, SourceError> {
        let slice: Vec<&str> = skip_client.into_iter().collect();
        self.resolve_audio_fmp4_excluding(video_id, &slice)
    }

    /// Like [`Self::resolve_audio_fmp4_retry`], skipping every client in `skip_clients`.
    pub fn resolve_audio_fmp4_excluding(
        &self,
        video_id: &str,
        skip_clients: &[&str],
    ) -> Result<AudioFmp4Stream, SourceError> {
        let trimmed = video_id.trim();
        if trimmed.is_empty() {
            return Err(SourceError::InvalidInput(
                "video id cannot be empty".to_string(),
            ));
        }
        if self.is_rate_limited() {
            return Err(SourceError::RateLimited);
        }
        self.audio_fmp4_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(trimmed);

        let high_quality = self.high_quality();
        let mut web_remix_fallback: Option<AudioFmp4Stream> = None;
        if high_quality
            && !skip_clients.contains(&WEB_REMIX_CLIENT_NAME)
            && !self.auth_stream_rejected.load(Ordering::Relaxed)
        {
            if let Some(auth) = self.auth_snapshot() {
                match self.resolve_audio_fmp4_web_remix(trimmed, high_quality, &auth) {
                    Ok(stream) if stream.bitrate > STANDARD_AUDIO_MAX_BPS => return Ok(stream),
                    Ok(stream) => web_remix_fallback = Some(stream),
                    Err(err @ (SourceError::RateLimited | SourceError::BlockedByChallenge(_))) => {
                        return Err(err);
                    }
                    Err(err) => {
                        debug!(
                            "WEB_REMIX excluded-retry missed {trimmed} ({err}); using anonymous profiles"
                        );
                    }
                }
            }
        }

        match self.resolve_audio_fmp4_with_profiles(
            trimmed,
            high_quality,
            None,
            &CLIENT_PROFILES,
            skip_clients,
        ) {
            Ok(stream) => Ok(stream),
            Err(err @ (SourceError::RateLimited | SourceError::BlockedByChallenge(_))) => Err(err),
            Err(err) => web_remix_fallback.ok_or(err),
        }
    }

    fn post_web_remix_player(
        &self,
        trimmed: &str,
        auth: &AuthCookies,
    ) -> Result<(Value, Option<PlayerJsMeta>), SourceError> {
        let player_meta = match self.js_solver.resolve_player_meta(&self.transport) {
            Ok(meta) => Some(meta),
            Err(err @ (SourceError::RateLimited | SourceError::BlockedByChallenge(_))) => {
                self.mark_rate_limited();
                return Err(err);
            }
            Err(err) => {
                debug!("player JS meta discovery skipped for {trimmed}: {err}");
                None
            }
        };

        let page_id = self.page_id();
        let mut context = json!({
            "client": {
                "clientName": WEB_REMIX_CLIENT_NAME,
                "clientVersion": WEB_REMIX_CLIENT_VERSION,
                "hl": "en",
                "gl": "US",
            }
        });
        if let (Some(pid), Some(ctx_obj)) = (page_id.as_deref(), context.as_object_mut()) {
            ctx_obj.insert("user".to_string(), json!({ "onBehalfOfUser": pid }));
        }
        let mut content_ctx = json!({ "html5Preference": "HTML5_PREF_WANTS" });
        if let (Some(sts), Some(obj)) = (
            player_meta.as_ref().and_then(|m| m.sts),
            content_ctx.as_object_mut(),
        ) {
            obj.insert("signatureTimestamp".to_string(), json!(sts));
        }
        let payload_body = serde_json::to_string(&json!({
            "context": context,
            "videoId": trimmed,
            "contentCheckOk": true,
            "racyCheckOk": true,
            "playbackContext": {
                "contentPlaybackContext": content_ctx
            }
        }))?;

        let sapi_header = auth.current_sapisidhash(YTM_ORIGIN);
        let referer = format!("{YTM_ORIGIN}/");
        let mut headers = vec![
            ("User-Agent", WEB_REMIX_USER_AGENT),
            ("X-YouTube-Client-Name", WEB_REMIX_CLIENT_ID),
            ("X-YouTube-Client-Version", WEB_REMIX_CLIENT_VERSION),
            ("Origin", YTM_ORIGIN),
            ("Referer", referer.as_str()),
            ("X-Origin", YTM_ORIGIN),
            ("Cookie", auth.cookie_header()),
            ("X-Goog-AuthUser", "0"),
        ];
        if let Some(ref sapi) = sapi_header {
            headers.push(("Authorization", sapi.as_str()));
        }
        if let Some(ref pid) = page_id {
            headers.push(("X-Goog-PageId", pid.as_str()));
        }

        self.limiter.acquire();
        let resp = self.transport.send_request(
            "POST",
            YTM_PLAYER_URL,
            &headers,
            Some(payload_body.as_bytes()),
            true,
        )?;
        if !resp.set_cookies.is_empty() {
            let _ = self.update_rotated_cookies(&resp.set_cookies);
        }
        let resp_body = String::from_utf8_lossy(&resp.bytes);

        if resp.status == 401 {
            debug!("WEB_REMIX returned HTTP 401; marking auth stream rejected");
            self.mark_auth_stream_rejected();
            return Err(SourceError::AuthRequired);
        }
        if let Err(err) = check_player_http_safety(resp.status, &resp_body) {
            if matches!(
                err,
                SourceError::RateLimited | SourceError::BlockedByChallenge(_)
            ) {
                self.mark_rate_limited();
            }
            return Err(err);
        }

        let root: Value = serde_json::from_str(&resp_body)?;
        if is_logged_out_response(&root) {
            debug!("WEB_REMIX reported loggedOut=true; marking auth stream rejected");
            self.mark_auth_stream_rejected();
            return Err(SourceError::AuthRequired);
        }
        if let Err(err) = check_playability(&root) {
            if matches!(err, SourceError::BlockedByChallenge(_)) {
                self.mark_rate_limited();
                return Err(err);
            }
            if is_login_required_playability(&root) {
                debug!(
                    "WEB_REMIX returned LOGIN_REQUIRED with cookies; marking auth stream rejected"
                );
                self.mark_auth_stream_rejected();
                return Err(SourceError::AuthRequired);
            }
            return Err(err);
        }

        Ok((root, player_meta))
    }

    fn resolve_audio_fmp4_web_remix(
        &self,
        trimmed: &str,
        high_quality: bool,
        auth: &AuthCookies,
    ) -> Result<AudioFmp4Stream, SourceError> {
        let (root, player_meta) = self.post_web_remix_player(trimmed, auth)?;
        let (fmp4_streams, _) =
            self.extract_deciphered_web_remix_audio(&root, player_meta.as_ref())?;
        let Some(stream) = select_best_audio_fmp4(&fmp4_streams, high_quality) else {
            return Err(SourceError::Parse(
                "WEB_REMIX returned no fMP4 AAC audio stream".to_string(),
            ));
        };
        if stream.bitrate > STANDARD_AUDIO_MAX_BPS {
            self.store_audio_fmp4_cache(trimmed, fmp4_streams);
        }
        Ok(stream)
    }

    fn resolve_direct_audio_web_remix(
        &self,
        trimmed: &str,
        high_quality: bool,
        auth: &AuthCookies,
    ) -> Result<DirectStream, SourceError> {
        let (root, player_meta) = self.post_web_remix_player(trimmed, auth)?;
        let (fmp4_streams, direct_candidates) =
            self.extract_deciphered_web_remix_audio(&root, player_meta.as_ref())?;
        if !fmp4_streams.is_empty() {
            let has_hq = fmp4_streams
                .iter()
                .any(|(_, s)| s.bitrate > STANDARD_AUDIO_MAX_BPS);
            if has_hq {
                self.store_audio_fmp4_cache(trimmed, fmp4_streams);
            }
        }
        let best = select_best_audio(&direct_candidates, high_quality).ok_or_else(|| {
            SourceError::Parse("WEB_REMIX returned no direct audio stream".to_string())
        })?;
        let expires_in_secs = root
            .get("streamingData")
            .and_then(|s| parse_u64_field(s.get("expiresInSeconds")));
        let duration_secs = root
            .get("videoDetails")
            .and_then(|v| v.get("lengthSeconds"))
            .and_then(parse_f64_field)
            .filter(|d| d.is_finite() && *d > 0.0)
            .or_else(|| {
                direct_candidates
                    .iter()
                    .find_map(|f| f.approx_duration_ms)
                    .map(|ms| ms as f64 / 1000.0)
                    .filter(|d| d.is_finite() && *d > 0.0)
            });
        Ok(DirectStream {
            video_id: trimmed.to_string(),
            stream_url: best.url.clone(),
            audio_url: None,
            user_agent: WEB_REMIX_USER_AGENT.to_string(),
            duration_secs,
            expires_in_secs,
            client_name: WEB_REMIX_CLIENT_NAME,
            is_hls: false,
            itag: best.itag,
            bitrate: Some(best.bitrate),
        })
    }

    fn store_audio_fmp4_cache(&self, video_id: &str, streams: Vec<(bool, AudioFmp4Stream)>) {
        if streams.is_empty() {
            return;
        }
        let now = Instant::now();
        let mut guard = self
            .audio_fmp4_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        guard.retain(|_, (exp, _)| *exp > now);
        if guard.len() >= FMP4_CACHE_MAX_ENTRIES && !guard.contains_key(video_id) {
            if let Some(oldest_key) = guard
                .iter()
                .min_by_key(|(_, (exp, _))| *exp)
                .map(|(k, _)| k.clone())
            {
                guard.remove(&oldest_key);
            }
        }
        guard.insert(video_id.to_string(), (now + FMP4_CACHE_TTL, streams));
    }

    fn extract_deciphered_web_remix_audio(
        &self,
        root: &Value,
        player_meta: Option<&PlayerJsMeta>,
    ) -> Result<DecipheredWebRemixAudio, SourceError> {
        let Some(formats) = root
            .get("streamingData")
            .and_then(|s| s.get("adaptiveFormats"))
            .and_then(Value::as_array)
        else {
            return Ok((Vec::new(), Vec::new()));
        };

        let details_duration_ms = root
            .get("videoDetails")
            .and_then(|d| parse_u64_field(d.get("lengthSeconds")))
            .filter(|&s| s > 0)
            .map(|s| s.saturating_mul(1000));

        struct PendingFormat<'a> {
            obj: &'a serde_json::Map<String, Value>,
            mime_type: String,
            plain_url: Option<String>,
            cipher: Option<js_solver::CipherParts>,
            n_challenge: Option<String>,
        }

        let mut pending: Vec<PendingFormat<'_>> = Vec::new();
        let mut solve_req = SolveRequest::default();

        for entry in formats {
            let Some(obj) = entry.as_object() else {
                continue;
            };
            if obj
                .get("drmFamilies")
                .and_then(Value::as_array)
                .is_some_and(|drm| !drm.is_empty())
            {
                continue;
            }
            let mime_type = obj
                .get("mimeType")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            if !mime_type.starts_with("audio/") {
                continue;
            }

            let plain_url = obj
                .get("url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|u| is_http_url(u))
                .map(str::to_string);

            let cipher = if plain_url.is_none() {
                obj.get("signatureCipher")
                    .or_else(|| obj.get("cipher"))
                    .and_then(Value::as_str)
                    .and_then(js_solver::parse_signature_cipher)
            } else {
                None
            };

            let base_url = plain_url
                .as_deref()
                .or_else(|| cipher.as_ref().map(|c| c.url.as_str()));
            let Some(base_url) = base_url else {
                continue;
            };
            let n_challenge =
                js_solver::extract_query_param(base_url, "n").filter(|n| !n.is_empty());

            if let Some(ref c) = cipher {
                if !solve_req.sig.contains(&c.s) {
                    solve_req.sig.push(c.s.clone());
                }
            }
            if let Some(ref n) = n_challenge {
                if !solve_req.n.contains(n) {
                    solve_req.n.push(n.clone());
                }
            }

            pending.push(PendingFormat {
                obj,
                mime_type,
                plain_url,
                cipher,
                n_challenge,
            });
        }

        let solved = if !solve_req.sig.is_empty() || !solve_req.n.is_empty() {
            let owned_meta;
            let meta = match player_meta {
                Some(m) => m,
                None => {
                    owned_meta = self.js_solver.resolve_player_meta(&self.transport)?;
                    &owned_meta
                }
            };
            self.js_solver.solve(&self.transport, meta, solve_req)?
        } else {
            js_solver::SolveResponse::default()
        };

        let mut fmp4_out = Vec::new();
        let mut direct_out = Vec::new();

        for item in pending {
            let mut resolved_url = match (item.plain_url, item.cipher) {
                (Some(url), _) => url,
                (None, Some(parts)) => {
                    let Some(sig) = solved.sig.get(&parts.s) else {
                        continue;
                    };
                    js_solver::set_query_param(&parts.url, &parts.sp, sig)
                }
                (None, None) => continue,
            };
            if let Some(ref n) = item.n_challenge {
                if let Some(solved_n) = solved.n.get(n) {
                    resolved_url = js_solver::set_query_param(&resolved_url, "n", solved_n);
                } else {
                    continue;
                }
            }

            let obj = item.obj;
            let itag = parse_u64_field(obj.get("itag")).and_then(|n| u32::try_from(n).ok());
            let bitrate = parse_u64_field(obj.get("averageBitrate"))
                .or_else(|| parse_u64_field(obj.get("bitrate")))
                .unwrap_or(0);
            let approx_duration_ms = parse_u64_field(obj.get("approxDurationMs"))
                .filter(|&d| d > 0)
                .or(details_duration_ms);
            let is_default_audio = obj
                .get("audioTrack")
                .and_then(|t| t.get("audioIsDefault"))
                .and_then(Value::as_bool)
                .unwrap_or(true);

            if item.mime_type.starts_with("audio/mp4") && item.mime_type.contains("mp4a") {
                if let (Some((_, init_end)), Some(index)) = (
                    parse_byte_range(obj.get("initRange")),
                    parse_byte_range(obj.get("indexRange")),
                ) {
                    if init_end > 0 && index.1 > index.0 {
                        let sample_rate = parse_u64_field(obj.get("audioSampleRate"))
                            .and_then(|n| u32::try_from(n).ok())
                            .filter(|&r| r > 0)
                            .unwrap_or(44_100);
                        let channels = parse_u64_field(obj.get("audioChannels"))
                            .and_then(|n| u16::try_from(n).ok())
                            .filter(|&c| c > 0)
                            .unwrap_or(2);
                        fmp4_out.push((
                            is_default_audio,
                            AudioFmp4Stream {
                                url: resolved_url.clone(),
                                sample_rate,
                                channels,
                                bitrate,
                                duration_ms: approx_duration_ms,
                                init_end,
                                index,
                                user_agent: WEB_REMIX_USER_AGENT.to_string(),
                                client_name: WEB_REMIX_CLIENT_NAME,
                                itag,
                            },
                        ));
                    }
                }
            }

            direct_out.push(FormatCandidate {
                itag,
                url: resolved_url,
                mime_type: item.mime_type,
                bitrate,
                height: 0,
                fps: None,
                approx_duration_ms,
                is_default_audio,
            });
        }

        Ok((fmp4_out, direct_out))
    }

    fn resolve_audio_fmp4_with_profiles(
        &self,
        trimmed: &str,
        high_quality: bool,
        auth: Option<&AuthCookies>,
        profiles: &[InnerTubeClientProfile],
        skip_clients: &[&str],
    ) -> Result<AudioFmp4Stream, SourceError> {
        let mut last_err: Option<SourceError> = None;
        let mut cached_visitor_data: Option<Option<String>> = None;

        for profile in profiles {
            if skip_clients.contains(&profile.client_name) {
                continue;
            }
            let visitor_data = if profile.needs_visitor_data {
                let fetched = match cached_visitor_data {
                    Some(ref cached) => cached.clone(),
                    None => {
                        let v = self.get_or_fetch_visitor_data()?;
                        cached_visitor_data = Some(v.clone());
                        v
                    }
                };
                match fetched {
                    Some(vd) => Some(vd),
                    None => continue,
                }
            } else {
                None
            };

            self.limiter.acquire();
            let payload_body =
                serde_json::to_string(&profile.payload(trimmed, visitor_data.as_deref()))?;
            let sapi_header = auth.and_then(|cookies| cookies.current_sapisidhash(YT_ORIGIN));
            let mut headers = vec![
                ("User-Agent", profile.user_agent),
                ("X-YouTube-Client-Name", profile.client_id_header),
                ("X-YouTube-Client-Version", profile.client_version),
                ("Origin", YT_ORIGIN),
            ];
            if let Some(ref vd) = visitor_data {
                headers.push(("X-Goog-Visitor-Id", vd.as_str()));
            }
            if let Some(cookies) = auth {
                headers.push(("Cookie", cookies.cookie_header()));
                if let Some(ref sapi) = sapi_header {
                    headers.push(("Authorization", sapi.as_str()));
                }
            }

            let resp = match self
                .transport
                .post_json(YT_PLAYER_URL, &headers, &payload_body)
            {
                Ok(r) => r,
                Err(err) => {
                    last_err = Some(err);
                    continue;
                }
            };
            if let Err(err) = check_player_http_safety(resp.status, &resp.body) {
                if matches!(
                    err,
                    SourceError::RateLimited | SourceError::BlockedByChallenge(_)
                ) {
                    self.mark_rate_limited();
                    return Err(err);
                }
                last_err = Some(err);
                continue;
            }
            let root: Value = match serde_json::from_str(&resp.body) {
                Ok(v) => v,
                Err(err) => {
                    last_err = Some(SourceError::Json(err));
                    continue;
                }
            };
            if let Err(err) = check_playability(&root) {
                if matches!(err, SourceError::BlockedByChallenge(_)) {
                    self.mark_rate_limited();
                    return Err(err);
                }
                last_err = Some(err);
                continue;
            }

            let extracted = extract_all_audio_fmp4_from_player_response(
                &root,
                profile.client_name,
                profile.user_agent,
            );
            if let Some(stream) = select_best_audio_fmp4(&extracted, high_quality) {
                let _ = self.cache_fmp4_streams(
                    trimmed,
                    &root,
                    profile.client_name,
                    profile.user_agent,
                );
                let _ = self.cache_audio_fmp4_streams(
                    trimmed,
                    &root,
                    profile.client_name,
                    profile.user_agent,
                );
                return Ok(stream);
            }
            let _ =
                self.cache_fmp4_streams(trimmed, &root, profile.client_name, profile.user_agent);
            last_err = Some(SourceError::Parse(format!(
                "InnerTube {} returned no fMP4 AAC audio stream",
                profile.client_name
            )));
        }

        Err(last_err.unwrap_or_else(|| {
            SourceError::Parse("no fMP4 AAC audio stream available".to_string())
        }))
    }

    /// Resolves a fragmented MP4 H.264 (`avc1`) video stream with byte-range `initRange`/`indexRange`
    /// metadata via InnerTube clients, ready for chunked native decoding.
    pub fn resolve_video_fmp4(
        &self,
        video_id: &str,
        max_height: u32,
    ) -> Result<VideoFmp4Stream, SourceError> {
        match self.resolve_video_fmp4_inner(video_id, max_height, false, &[])? {
            ResolvedVideo::Fmp4(fmp4) => Ok(fmp4),
            ResolvedVideo::Direct(_) => Err(SourceError::Parse(
                "no fMP4 H.264 video stream available".to_string(),
            )),
        }
    }

    /// Re-resolves a fragmented MP4 H.264 video stream skipping every client in `skip_clients`.
    pub fn resolve_video_fmp4_excluding(
        &self,
        video_id: &str,
        max_height: u32,
        skip_clients: &[&str],
    ) -> Result<VideoFmp4Stream, SourceError> {
        let trimmed = video_id.trim();
        if !skip_clients.is_empty() && !trimmed.is_empty() {
            self.fmp4_cache
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(trimmed);
        }
        match self.resolve_video_fmp4_inner(video_id, max_height, false, skip_clients)? {
            ResolvedVideo::Fmp4(fmp4) => Ok(fmp4),
            ResolvedVideo::Direct(_) => Err(SourceError::Parse(
                "no fMP4 H.264 video stream available".to_string(),
            )),
        }
    }

    /// Resolves an fMP4 H.264 video stream from cache or InnerTube in a single pass, returning a
    /// direct/HLS stream fallback immediately if the server omits `initRange`/`indexRange`.
    pub fn resolve_video_fmp4_or_direct(
        &self,
        video_id: &str,
        max_height: u32,
    ) -> Result<ResolvedVideo, SourceError> {
        self.resolve_video_fmp4_inner(video_id, max_height, true, &[])
    }

    fn resolve_video_fmp4_inner(
        &self,
        video_id: &str,
        max_height: u32,
        allow_direct_fallback: bool,
        skip_clients: &[&str],
    ) -> Result<ResolvedVideo, SourceError> {
        let trimmed = video_id.trim();
        if trimmed.is_empty() {
            return Err(SourceError::InvalidInput(
                "video id cannot be empty".to_string(),
            ));
        }
        if self.is_rate_limited() {
            return Err(SourceError::RateLimited);
        }
        if skip_clients.is_empty() {
            if let Some(cached) = self.cached_fmp4(trimmed, max_height) {
                return Ok(ResolvedVideo::Fmp4(cached));
            }
        }

        let throttled_visionos = self.visionos_video_throttled.load(Ordering::Relaxed);
        let mut last_err: Option<SourceError> = None;
        let mut fallback_direct: Option<DirectStream> = None;
        let mut cached_visitor_data: Option<Option<String>> = None;

        for profile in &CLIENT_PROFILES {
            if skip_clients.contains(&profile.client_name)
                || (throttled_visionos && profile.client_name == "VISIONOS")
            {
                continue;
            }
            let visitor_data = if profile.needs_visitor_data {
                let fetched = match cached_visitor_data {
                    Some(ref cached) => cached.clone(),
                    None => {
                        let v = self.get_or_fetch_visitor_data()?;
                        cached_visitor_data = Some(v.clone());
                        v
                    }
                };
                match fetched {
                    Some(vd) => Some(vd),
                    None => continue,
                }
            } else {
                None
            };

            self.limiter.acquire();
            let payload_body =
                serde_json::to_string(&profile.payload(trimmed, visitor_data.as_deref()))?;
            let mut headers = vec![
                ("User-Agent", profile.user_agent),
                ("X-YouTube-Client-Name", profile.client_id_header),
                ("X-YouTube-Client-Version", profile.client_version),
                ("Origin", YT_ORIGIN),
            ];
            if let Some(ref vd) = visitor_data {
                headers.push(("X-Goog-Visitor-Id", vd.as_str()));
            }
            let resp = match self
                .transport
                .post_json(YT_PLAYER_URL, &headers, &payload_body)
            {
                Ok(r) => r,
                Err(err) => {
                    last_err = Some(err);
                    continue;
                }
            };
            if let Err(err) = check_player_http_safety(resp.status, &resp.body) {
                if matches!(
                    err,
                    SourceError::RateLimited | SourceError::BlockedByChallenge(_)
                ) {
                    self.mark_rate_limited();
                    return Err(err);
                }
                last_err = Some(err);
                continue;
            }
            let root: Value = match serde_json::from_str(&resp.body) {
                Ok(v) => v,
                Err(err) => {
                    last_err = Some(SourceError::Json(err));
                    continue;
                }
            };
            if let Err(err) = check_playability(&root) {
                if matches!(err, SourceError::BlockedByChallenge(_)) {
                    self.mark_rate_limited();
                    return Err(err);
                }
                last_err = Some(err);
                continue;
            }
            let cached =
                self.cache_fmp4_streams(trimmed, &root, profile.client_name, profile.user_agent);
            let _ = self.cache_audio_fmp4_streams(
                trimmed,
                &root,
                profile.client_name,
                profile.user_agent,
            );
            if let Some(stream) = select_best_fmp4(&cached, max_height) {
                return Ok(ResolvedVideo::Fmp4(stream));
            }
            if allow_direct_fallback && fallback_direct.is_none() {
                if let Ok(stream) = parse_innertube_player_response_opts(
                    trimmed,
                    &root,
                    StreamMediaKind::Video,
                    profile.client_name,
                    profile.user_agent,
                    profile.prefer_hls_manifest,
                    true,
                    max_height,
                ) {
                    match self.finalize_stream(
                        trimmed,
                        profile,
                        StreamMediaKind::Video,
                        max_height,
                        stream,
                    ) {
                        Ok(valid) => fallback_direct = Some(valid),
                        Err(err) => last_err = Some(err),
                    }
                }
            }
            if last_err.is_none() {
                last_err = Some(SourceError::Parse(format!(
                    "{} returned no fMP4 H.264 stream with initRange/indexRange",
                    profile.client_name
                )));
            }
        }

        if let Some(direct) = fallback_direct {
            return Ok(ResolvedVideo::Direct(direct));
        }
        Err(last_err.unwrap_or_else(|| {
            SourceError::Parse("no fMP4 H.264 video stream available".to_string())
        }))
    }

    fn finalize_stream(
        &self,
        trimmed: &str,
        profile: &InnerTubeClientProfile,
        kind: StreamMediaKind,
        max_video_height: u32,
        mut stream: DirectStream,
    ) -> Result<DirectStream, SourceError> {
        if stream.is_hls {
            let headers = [("User-Agent", stream.user_agent.as_str())];
            match self.transport.get_bytes(&stream.stream_url, &headers) {
                Ok(resp) if (200..300).contains(&resp.status) => {
                    if let Ok(m3u8_text) = std::str::from_utf8(&resp.bytes) {
                        if let Some((selected_url, selected_audio)) =
                            select_hls_media_variant_for_height(m3u8_text, kind, max_video_height)
                        {
                            debug!(
                                "Extracted {} HLS sub-playlist for {trimmed} (external_audio={})",
                                profile.client_name,
                                selected_audio.is_some()
                            );
                            stream.stream_url = selected_url;
                            stream.audio_url = selected_audio;
                        }
                    }
                }
                Ok(resp) => {
                    debug!(
                        "HLS master playlist fetch for {trimmed} returned HTTP {}; keeping manifest URL",
                        resp.status
                    );
                }
                Err(err) => {
                    debug!(
                        "HLS master playlist fetch for {trimmed} failed ({err}); keeping manifest URL"
                    );
                }
            }
            if url_has_epbp_flag(&stream.stream_url)
                || stream.audio_url.as_deref().is_some_and(url_has_epbp_flag)
            {
                if kind == StreamMediaKind::Video {
                    debug!(
                        "InnerTube {} HLS video stream for {trimmed} carries epbp=1; trying next profile",
                        profile.client_name
                    );
                } else {
                    debug!(
                        "InnerTube {} HLS stream for {trimmed} carries epbp=1 (broken 404); deferring to fallback",
                        profile.client_name
                    );
                }
                return Err(SourceError::Parse(
                    "InnerTube HLS stream carries epbp=1; deferring to fallback".to_string(),
                ));
            }
        } else if kind == StreamMediaKind::Video
            && url_has_epbp_flag(&stream.stream_url)
            && !matches!(profile.client_name, "VISIONOS" | "IOS_PRODUCER")
        {
            debug!(
                "InnerTube {} direct video stream for {trimmed} carries epbp=1; trying next profile",
                profile.client_name
            );
            return Err(SourceError::Parse(
                "InnerTube direct video stream carries epbp=1".to_string(),
            ));
        }
        Ok(stream)
    }

    fn resolve_stream_for_height(
        &self,
        video_id: &str,
        kind: StreamMediaKind,
        max_height: u32,
    ) -> Result<DirectStream, SourceError> {
        let trimmed = video_id.trim();
        if trimmed.is_empty() {
            return Err(SourceError::InvalidInput(
                "video id cannot be empty".to_string(),
            ));
        }
        if self.is_rate_limited() {
            return Err(SourceError::RateLimited);
        }

        let high_quality = self.high_quality();
        let active_auth = (kind == StreamMediaKind::Audio
            && high_quality
            && !self.auth_stream_rejected.load(Ordering::Relaxed))
        .then(|| self.auth_snapshot())
        .flatten();

        let mut web_remix_fallback: Option<DirectStream> = None;
        if let Some(ref auth) = active_auth {
            match self.resolve_direct_audio_web_remix(trimmed, high_quality, auth) {
                Ok(stream) if stream.bitrate.unwrap_or(0) > STANDARD_AUDIO_MAX_BPS => {
                    return Ok(stream);
                }
                Ok(stream) => {
                    debug!(
                        "WEB_REMIX direct audio for {trimmed} stayed standard ({:?} bps); trying anonymous profile for this track without locking auth",
                        stream.bitrate
                    );
                    web_remix_fallback = Some(stream);
                }
                Err(err @ (SourceError::RateLimited | SourceError::BlockedByChallenge(_))) => {
                    return Err(err);
                }
                Err(err) => {
                    debug!(
                        "WEB_REMIX direct audio resolution missed {trimmed} ({err}); falling back anonymously for this track"
                    );
                }
            }
        }

        let skip_clients: &[&str] = match kind {
            StreamMediaKind::Audio if self.visionos_audio_throttled.load(Ordering::Relaxed) => {
                &["VISIONOS"]
            }
            StreamMediaKind::Video if self.visionos_video_throttled.load(Ordering::Relaxed) => {
                &["VISIONOS"]
            }
            _ => &[],
        };
        match self.resolve_with_profiles(
            trimmed,
            kind,
            high_quality,
            max_height,
            None,
            &CLIENT_PROFILES,
            skip_clients,
        ) {
            Ok(stream) => Ok(stream),
            Err(err @ (SourceError::RateLimited | SourceError::BlockedByChallenge(_))) => Err(err),
            Err(err) => web_remix_fallback.ok_or(err),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_with_profiles(
        &self,
        trimmed: &str,
        kind: StreamMediaKind,
        high_quality: bool,
        max_video_height: u32,
        auth: Option<&AuthCookies>,
        profiles: &[InnerTubeClientProfile],
        skip_clients: &[&str],
    ) -> Result<DirectStream, SourceError> {
        let mut last_err: Option<SourceError> = None;
        let mut cached_visitor_data: Option<Option<String>> = None;

        for profile in profiles {
            if skip_clients.contains(&profile.client_name) {
                continue;
            }
            let visitor_data = if profile.needs_visitor_data {
                let fetched = match cached_visitor_data {
                    Some(ref cached) => cached.clone(),
                    None => {
                        let v = self.get_or_fetch_visitor_data()?;
                        cached_visitor_data = Some(v.clone());
                        v
                    }
                };
                match fetched {
                    Some(vd) => Some(vd),
                    None => {
                        debug!(
                            "skipping {} for {trimmed}: visitorData unavailable",
                            profile.client_name
                        );
                        continue;
                    }
                }
            } else {
                None
            };

            self.limiter.acquire();
            let payload_body =
                serde_json::to_string(&profile.payload(trimmed, visitor_data.as_deref()))?;
            let sapi_header = auth.and_then(|cookies| cookies.current_sapisidhash(YT_ORIGIN));
            let mut headers = vec![
                ("User-Agent", profile.user_agent),
                ("X-YouTube-Client-Name", profile.client_id_header),
                ("X-YouTube-Client-Version", profile.client_version),
                ("Origin", YT_ORIGIN),
            ];
            if let Some(ref vd) = visitor_data {
                headers.push(("X-Goog-Visitor-Id", vd.as_str()));
            }
            if let Some(cookies) = auth {
                headers.push(("Cookie", cookies.cookie_header()));
                if let Some(ref sapi) = sapi_header {
                    headers.push(("Authorization", sapi.as_str()));
                }
            }

            let resp = match self
                .transport
                .post_json(YT_PLAYER_URL, &headers, &payload_body)
            {
                Ok(r) => r,
                Err(err) => {
                    debug!(
                        "InnerTube {} request failed for {trimmed}: {err}",
                        profile.client_name
                    );
                    last_err = Some(err);
                    continue;
                }
            };

            if let Err(err) = check_player_http_safety(resp.status, &resp.body) {
                if matches!(
                    err,
                    SourceError::RateLimited | SourceError::BlockedByChallenge(_)
                ) {
                    self.mark_rate_limited();
                    return Err(err);
                }
                debug!(
                    "InnerTube {} HTTP error for {trimmed}: {err}",
                    profile.client_name
                );
                last_err = Some(err);
                continue;
            }

            let root: Value = match serde_json::from_str(&resp.body) {
                Ok(v) => v,
                Err(err) => {
                    let src_err = SourceError::Json(err);
                    last_err = Some(src_err);
                    continue;
                }
            };

            if check_playability(&root).is_ok() {
                self.cache_fmp4_streams(trimmed, &root, profile.client_name, profile.user_agent);
                self.cache_audio_fmp4_streams(
                    trimmed,
                    &root,
                    profile.client_name,
                    profile.user_agent,
                );
            }

            match parse_innertube_player_response_opts(
                trimmed,
                &root,
                kind,
                profile.client_name,
                profile.user_agent,
                profile.prefer_hls_manifest,
                high_quality,
                max_video_height,
            ) {
                Ok(stream) => {
                    let is_hls = stream.is_hls;
                    match self.finalize_stream(trimmed, profile, kind, max_video_height, stream) {
                        Ok(finalized) => return Ok(finalized),
                        Err(err) if is_hls && kind != StreamMediaKind::Video => return Err(err),
                        Err(err) => {
                            last_err = Some(err);
                            continue;
                        }
                    }
                }
                Err(err @ (SourceError::RateLimited | SourceError::BlockedByChallenge(_))) => {
                    self.mark_rate_limited();
                    return Err(err);
                }
                Err(err) => {
                    debug!(
                        "InnerTube {} did not yield direct stream for {trimmed}: {err}",
                        profile.client_name
                    );
                    last_err = Some(err);
                }
            }
        }

        Err(last_err.unwrap_or_else(|| {
            SourceError::Parse("InnerTube returned no playable direct stream".to_string())
        }))
    }
}

#[derive(Debug, Clone)]
struct FormatCandidate {
    itag: Option<u32>,
    url: String,
    mime_type: String,
    bitrate: u64,
    height: u32,
    fps: Option<u32>,
    approx_duration_ms: Option<u64>,
    is_default_audio: bool,
}

/// Parses an InnerTube `/youtubei/v1/player` JSON payload into a direct stream ready for `libmpv`.
pub fn parse_innertube_player_response(
    video_id: &str,
    root: &Value,
    kind: StreamMediaKind,
    client_name: &'static str,
    user_agent: &str,
    prefer_hls_manifest: bool,
) -> Result<DirectStream, SourceError> {
    parse_innertube_player_response_with_quality(
        video_id,
        root,
        kind,
        client_name,
        user_agent,
        prefer_hls_manifest,
        true,
    )
}

/// Parses an InnerTube `/youtubei/v1/player` JSON payload with explicit audio quality preference.
pub fn parse_innertube_player_response_with_quality(
    video_id: &str,
    root: &Value,
    kind: StreamMediaKind,
    client_name: &'static str,
    user_agent: &str,
    prefer_hls_manifest: bool,
    high_quality: bool,
) -> Result<DirectStream, SourceError> {
    parse_innertube_player_response_opts(
        video_id,
        root,
        kind,
        client_name,
        user_agent,
        prefer_hls_manifest,
        high_quality,
        1080,
    )
}

#[allow(clippy::too_many_arguments)]
fn parse_innertube_player_response_opts(
    video_id: &str,
    root: &Value,
    kind: StreamMediaKind,
    client_name: &'static str,
    user_agent: &str,
    prefer_hls_manifest: bool,
    high_quality: bool,
    max_video_height: u32,
) -> Result<DirectStream, SourceError> {
    check_playability(root)?;

    let streaming_data = root
        .get("streamingData")
        .and_then(Value::as_object)
        .ok_or_else(|| SourceError::Parse("missing streamingData object".to_string()))?;

    let expires_in_secs = parse_u64_field(streaming_data.get("expiresInSeconds"));
    let video_duration_secs = root
        .get("videoDetails")
        .and_then(|v| v.get("lengthSeconds"))
        .and_then(parse_f64_field)
        .filter(|d| d.is_finite() && *d > 0.0);

    let hls_manifest_url = streaming_data
        .get("hlsManifestUrl")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|u| is_http_url(u))
        .map(str::to_string);

    if prefer_hls_manifest {
        if let Some(hls_url) = hls_manifest_url {
            return Ok(DirectStream {
                video_id: video_id.to_string(),
                stream_url: hls_url,
                audio_url: None,
                user_agent: user_agent.to_string(),
                duration_secs: video_duration_secs,
                expires_in_secs,
                client_name: hls_client_label(client_name),
                is_hls: true,
                itag: None,
                bitrate: None,
            });
        }
    }

    let adaptive = extract_direct_formats(streaming_data.get("adaptiveFormats"));
    let muxed = extract_direct_formats(streaming_data.get("formats"));

    let fallback_duration = adaptive
        .iter()
        .chain(muxed.iter())
        .find_map(|f| f.approx_duration_ms)
        .map(|ms| ms as f64 / 1000.0)
        .filter(|d| d.is_finite() && *d > 0.0);
    let duration_secs = video_duration_secs.or(fallback_duration);

    let best_audio = select_best_audio(&adaptive, high_quality);
    let best_video = select_best_video(&adaptive, max_video_height);

    match kind {
        StreamMediaKind::Audio => {
            if let Some(audio) = best_audio {
                return Ok(DirectStream {
                    video_id: video_id.to_string(),
                    stream_url: audio.url.clone(),
                    audio_url: None,
                    user_agent: user_agent.to_string(),
                    duration_secs,
                    expires_in_secs,
                    client_name,
                    is_hls: false,
                    itag: audio.itag,
                    bitrate: Some(audio.bitrate),
                });
            }
            if let Some(hls_url) = hls_manifest_url {
                return Ok(DirectStream {
                    video_id: video_id.to_string(),
                    stream_url: hls_url,
                    audio_url: None,
                    user_agent: user_agent.to_string(),
                    duration_secs,
                    expires_in_secs,
                    client_name: hls_client_label(client_name),
                    is_hls: true,
                    itag: None,
                    bitrate: None,
                });
            }
            if let Some(m) = select_best_muxed(&muxed, max_video_height) {
                return Ok(DirectStream {
                    video_id: video_id.to_string(),
                    stream_url: m.url.clone(),
                    audio_url: None,
                    user_agent: user_agent.to_string(),
                    duration_secs,
                    expires_in_secs,
                    client_name,
                    is_hls: false,
                    itag: m.itag,
                    bitrate: Some(m.bitrate),
                });
            }
            Err(SourceError::Parse(
                "no direct audio stream URL (signatureCipher-only or empty)".to_string(),
            ))
        }
        StreamMediaKind::Video => {
            if let (Some(video), Some(audio)) = (best_video, best_audio) {
                return Ok(DirectStream {
                    video_id: video_id.to_string(),
                    stream_url: video.url.clone(),
                    audio_url: Some(audio.url.clone()),
                    user_agent: user_agent.to_string(),
                    duration_secs,
                    expires_in_secs,
                    client_name,
                    is_hls: false,
                    itag: video.itag,
                    bitrate: Some(video.bitrate),
                });
            }
            if let Some(hls_url) = hls_manifest_url {
                return Ok(DirectStream {
                    video_id: video_id.to_string(),
                    stream_url: hls_url,
                    audio_url: None,
                    user_agent: user_agent.to_string(),
                    duration_secs,
                    expires_in_secs,
                    client_name: hls_client_label(client_name),
                    is_hls: true,
                    itag: None,
                    bitrate: None,
                });
            }
            if let Some(m) = select_best_muxed(&muxed, max_video_height) {
                return Ok(DirectStream {
                    video_id: video_id.to_string(),
                    stream_url: m.url.clone(),
                    audio_url: None,
                    user_agent: user_agent.to_string(),
                    duration_secs,
                    expires_in_secs,
                    client_name,
                    is_hls: false,
                    itag: m.itag,
                    bitrate: Some(m.bitrate),
                });
            }
            Err(SourceError::Parse(
                "no direct video stream URL (signatureCipher-only or empty)".to_string(),
            ))
        }
    }
}

fn hls_client_label(client_name: &'static str) -> &'static str {
    match client_name {
        "VISIONOS" => "VISIONOS_HLS",
        "IOS" => "IOS_HLS",
        _ => client_name,
    }
}

fn check_player_http_safety(status: u16, body: &str) -> Result<(), SourceError> {
    if status == 429 {
        return Err(SourceError::RateLimited);
    }
    if status == 403 || status == 503 {
        return Err(SourceError::BlockedByChallenge(format!(
            "HTTP {status} / verification challenge detected"
        )));
    }
    if (200..300).contains(&status) {
        let trimmed = body.trim_start();
        if !trimmed.starts_with('{') {
            let lower = trimmed.to_ascii_lowercase();
            if lower.contains("google.com/sorry") || lower.contains("captcha") {
                return Err(SourceError::BlockedByChallenge(format!(
                    "HTTP {status} / verification challenge detected"
                )));
            }
        }
        return Ok(());
    }
    Err(SourceError::Http(format!(
        "InnerTube /player returned HTTP {status}"
    )))
}

fn is_logged_out_response(root: &Value) -> bool {
    root.pointer("/responseContext/mainAppWebResponseContext/loggedOut")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn is_login_required_playability(root: &Value) -> bool {
    root.pointer("/playabilityStatus/status")
        .and_then(Value::as_str)
        .is_some_and(|s| s.eq_ignore_ascii_case("LOGIN_REQUIRED"))
}

fn check_playability(root: &Value) -> Result<(), SourceError> {
    let Some(ps) = root.get("playabilityStatus").and_then(Value::as_object) else {
        return Ok(());
    };
    let status = ps
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("UNKNOWN");
    let reason = ps.get("reason").and_then(Value::as_str).unwrap_or("");

    let mut combined = format!("{status} {reason}");
    if let Some(messages) = ps.get("messages").and_then(Value::as_array) {
        for msg in messages {
            if let Some(text) = msg.as_str() {
                combined.push(' ');
                combined.push_str(text);
            }
        }
    }

    let lower = combined.to_ascii_lowercase();
    if lower.contains("captcha") || lower.contains("too many requests") {
        return Err(SourceError::BlockedByChallenge(combined.trim().to_string()));
    }

    if status != "OK" {
        return Err(SourceError::Parse(format!(
            "playability {status}: {reason}"
        )));
    }
    Ok(())
}

fn extract_direct_formats(val: Option<&Value>) -> Vec<FormatCandidate> {
    let Some(arr) = val.and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|entry| {
            let obj = entry.as_object()?;
            if obj
                .get("drmFamilies")
                .and_then(Value::as_array)
                .is_some_and(|drm| !drm.is_empty())
            {
                return None;
            }
            let raw_url = obj.get("url").and_then(Value::as_str)?.trim();
            if !is_http_url(raw_url) {
                return None;
            }
            let itag = obj
                .get("itag")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok());
            let mime_type = obj
                .get("mimeType")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            let bitrate = parse_u64_field(obj.get("averageBitrate"))
                .or_else(|| parse_u64_field(obj.get("bitrate")))
                .unwrap_or(0);
            let height = parse_u64_field(obj.get("height"))
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(0);
            let fps = parse_u64_field(obj.get("fps")).and_then(|n| u32::try_from(n).ok());
            let approx_duration_ms = parse_u64_field(obj.get("approxDurationMs"));
            let is_default_audio = obj
                .get("audioTrack")
                .and_then(|t| t.get("audioIsDefault"))
                .and_then(Value::as_bool)
                .unwrap_or(true);

            Some(FormatCandidate {
                itag,
                url: raw_url.to_string(),
                mime_type,
                bitrate,
                height,
                fps,
                approx_duration_ms,
                is_default_audio,
            })
        })
        .collect()
}

fn audio_format_score(f: &FormatCandidate) -> (bool, u64, u64) {
    let effective_score = if f.mime_type.contains("opus") {
        f.bitrate.saturating_mul(115) / 100
    } else if f.mime_type.contains("mp4a") {
        f.bitrate
    } else {
        f.bitrate.saturating_mul(90) / 100
    };
    (f.is_default_audio, effective_score, f.bitrate)
}

fn select_best_audio(formats: &[FormatCandidate], high_quality: bool) -> Option<&FormatCandidate> {
    if high_quality {
        return formats
            .iter()
            .filter(|f| f.mime_type.starts_with("audio/"))
            .max_by_key(|f| audio_format_score(f));
    }

    if let Some(standard) = formats
        .iter()
        .filter(|f| {
            f.mime_type.starts_with("audio/")
                && (f.bitrate == 0 || f.bitrate <= STANDARD_AUDIO_MAX_BPS)
        })
        .max_by_key(|f| audio_format_score(f))
    {
        return Some(standard);
    }

    formats
        .iter()
        .filter(|f| f.mime_type.starts_with("audio/"))
        .min_by_key(|f| (!f.is_default_audio, f.bitrate))
}

fn video_height_rank(height: u32, max_height: u32) -> (bool, u32) {
    let cap = if max_height == 0 {
        1080
    } else {
        max_height.clamp(144, 2160)
    };
    let within_cap = height > 0 && height <= cap;
    let height_score = if height == 0 {
        0
    } else if within_cap {
        height
    } else {
        u32::MAX - height
    };
    (within_cap, height_score)
}

fn select_best_video(formats: &[FormatCandidate], max_height: u32) -> Option<&FormatCandidate> {
    formats
        .iter()
        .filter(|f| f.mime_type.starts_with("video/"))
        .max_by_key(|f| {
            let (within_cap, height_score) = video_height_rank(f.height, max_height);
            let non_av1 = !f.mime_type.contains("av01");
            (
                within_cap,
                non_av1,
                height_score,
                std::cmp::Reverse(f.fps.unwrap_or(30)),
                f.bitrate,
            )
        })
}

fn parse_byte_range(val: Option<&Value>) -> Option<(u64, u64)> {
    let obj = val?;
    let start = parse_u64_field(obj.get("start"))?;
    let end = parse_u64_field(obj.get("end"))?;
    Some((start, end))
}

fn extract_all_video_fmp4_from_player_response(
    root: &Value,
    client_name: &'static str,
    user_agent: &str,
) -> Vec<(u32, VideoFmp4Stream)> {
    let Some(formats) = root
        .get("streamingData")
        .and_then(|s| s.get("adaptiveFormats"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };

    formats
        .iter()
        .filter_map(|entry| {
            let obj = entry.as_object()?;
            if obj
                .get("drmFamilies")
                .and_then(Value::as_array)
                .is_some_and(|drm| !drm.is_empty())
            {
                return None;
            }
            let mime = obj
                .get("mimeType")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            if !mime.starts_with("video/mp4") || !mime.contains("avc1") {
                return None;
            }
            let url = obj
                .get("url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|u| is_http_url(u))?;
            let width = parse_u64_field(obj.get("width"))
                .and_then(|n| u32::try_from(n).ok())
                .filter(|&w| w > 0)?;
            let height = parse_u64_field(obj.get("height"))
                .and_then(|n| u32::try_from(n).ok())
                .filter(|&h| h > 0)?;
            let fps = parse_u64_field(obj.get("fps")).and_then(|n| u32::try_from(n).ok());
            let (_, init_end) = parse_byte_range(obj.get("initRange"))?;
            if init_end == 0 {
                return None;
            }
            let index = parse_byte_range(obj.get("indexRange"))?;
            if index.1 <= index.0 {
                return None;
            }
            let itag = parse_u64_field(obj.get("itag")).and_then(|n| u32::try_from(n).ok());
            Some((
                fps.unwrap_or(30),
                VideoFmp4Stream {
                    url: url.to_string(),
                    width,
                    height,
                    init_end,
                    index,
                    user_agent: user_agent.to_string(),
                    client_name,
                    itag,
                },
            ))
        })
        .collect()
}

fn select_best_fmp4(
    streams: &[(u32, VideoFmp4Stream)],
    max_height: u32,
) -> Option<VideoFmp4Stream> {
    let cap = if max_height == 0 {
        720
    } else {
        max_height.clamp(144, 1080)
    };
    streams
        .iter()
        .max_by_key(|(fps, s)| {
            let (within_cap, height_score) = video_height_rank(s.height, cap);
            (within_cap, height_score, std::cmp::Reverse(*fps))
        })
        .map(|(_, stream)| stream.clone())
}

#[allow(dead_code)]
fn parse_video_fmp4_from_player_response(
    root: &Value,
    max_height: u32,
    client_name: &'static str,
    user_agent: &str,
) -> Option<VideoFmp4Stream> {
    let streams = extract_all_video_fmp4_from_player_response(root, client_name, user_agent);
    select_best_fmp4(&streams, max_height)
}

fn extract_all_audio_fmp4_from_player_response(
    root: &Value,
    client_name: &'static str,
    user_agent: &str,
) -> Vec<(bool, AudioFmp4Stream)> {
    let Some(formats) = root
        .get("streamingData")
        .and_then(|s| s.get("adaptiveFormats"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let details_duration_ms = root
        .get("videoDetails")
        .and_then(|d| parse_u64_field(d.get("lengthSeconds")))
        .filter(|&s| s > 0)
        .map(|s| s.saturating_mul(1000));

    formats
        .iter()
        .filter_map(|entry| {
            let obj = entry.as_object()?;
            if obj
                .get("drmFamilies")
                .and_then(Value::as_array)
                .is_some_and(|drm| !drm.is_empty())
            {
                return None;
            }
            let mime = obj
                .get("mimeType")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            if !mime.starts_with("audio/mp4") || !mime.contains("mp4a") {
                return None;
            }
            let url = obj
                .get("url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|u| is_http_url(u))?;
            if url_has_epbp_flag(url) && !matches!(client_name, "VISIONOS" | "IOS_PRODUCER") {
                return None;
            }
            let (_, init_end) = parse_byte_range(obj.get("initRange"))?;
            if init_end == 0 {
                return None;
            }
            let index = parse_byte_range(obj.get("indexRange"))?;
            if index.1 <= index.0 {
                return None;
            }
            let bitrate = parse_u64_field(obj.get("averageBitrate"))
                .or_else(|| parse_u64_field(obj.get("bitrate")))
                .unwrap_or(0);
            let sample_rate = parse_u64_field(obj.get("audioSampleRate"))
                .and_then(|n| u32::try_from(n).ok())
                .filter(|&r| r > 0)
                .unwrap_or(44_100);
            let channels = parse_u64_field(obj.get("audioChannels"))
                .and_then(|n| u16::try_from(n).ok())
                .filter(|&c| c > 0)
                .unwrap_or(2);
            let duration_ms = parse_u64_field(obj.get("approxDurationMs"))
                .filter(|&d| d > 0)
                .or(details_duration_ms);
            let is_default_audio = obj
                .get("audioTrack")
                .and_then(|t| t.get("audioIsDefault"))
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let itag = parse_u64_field(obj.get("itag")).and_then(|n| u32::try_from(n).ok());

            Some((
                is_default_audio,
                AudioFmp4Stream {
                    url: url.to_string(),
                    sample_rate,
                    channels,
                    bitrate,
                    duration_ms,
                    init_end,
                    index,
                    user_agent: user_agent.to_string(),
                    client_name,
                    itag,
                },
            ))
        })
        .collect()
}

fn select_best_audio_fmp4(
    streams: &[(bool, AudioFmp4Stream)],
    high_quality: bool,
) -> Option<AudioFmp4Stream> {
    if high_quality {
        return streams
            .iter()
            .max_by_key(|(is_default, s)| (*is_default, s.bitrate))
            .map(|(_, s)| s.clone());
    }
    if let Some((_, standard)) = streams
        .iter()
        .filter(|(_, s)| s.bitrate == 0 || s.bitrate <= STANDARD_AUDIO_MAX_BPS)
        .max_by_key(|(is_default, s)| (*is_default, s.bitrate))
    {
        return Some(standard.clone());
    }
    streams
        .iter()
        .min_by_key(|(is_default, s)| (!*is_default, s.bitrate))
        .map(|(_, s)| s.clone())
}

fn select_best_muxed(formats: &[FormatCandidate], max_height: u32) -> Option<&FormatCandidate> {
    formats.iter().max_by_key(|f| {
        let (within_cap, height_score) = video_height_rank(f.height, max_height);
        let non_av1 = !f.mime_type.contains("av01");
        (within_cap, non_av1, height_score, f.bitrate)
    })
}

fn is_http_url(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

fn parse_u64_field(val: Option<&Value>) -> Option<u64> {
    let v = val?;
    if let Some(n) = v.as_u64() {
        return Some(n);
    }
    v.as_str().and_then(|s| s.trim().parse::<u64>().ok())
}

fn parse_f64_field(val: &Value) -> Option<f64> {
    if let Some(n) = val.as_f64() {
        return Some(n);
    }
    val.as_str().and_then(|s| s.trim().parse::<f64>().ok())
}

#[derive(Debug, Clone)]
struct HlsAudioTrack {
    group_id: String,
    uri: String,
    is_default: bool,
    is_autoselect: bool,
    quality_rank: u32,
}

#[derive(Debug, Clone)]
struct HlsVideoVariant {
    uri: String,
    height: u32,
    bandwidth: u64,
    non_av1: bool,
    audio_group: Option<String>,
}

/// Extracts a direct single-track HLS sub-playlist URL (and optional external audio URL for video)
/// from a YouTube HLS master manifest (`#EXT-X-MEDIA` / `#EXT-X-STREAM-INF`).
///
/// Passing a single-track sub-playlist to `libmpv` avoids probing all 15+ master variants at startup.
pub fn select_hls_media_variant(
    master_m3u8: &str,
    kind: StreamMediaKind,
) -> Option<(String, Option<String>)> {
    select_hls_media_variant_for_height(master_m3u8, kind, 1080)
}

/// Variant of [`select_hls_media_variant`] that caps video height at `max_height`.
pub fn select_hls_media_variant_for_height(
    master_m3u8: &str,
    kind: StreamMediaKind,
    max_height: u32,
) -> Option<(String, Option<String>)> {
    let lines: Vec<&str> = master_m3u8.lines().map(str::trim).collect();
    let mut audio_tracks = Vec::new();
    let mut video_variants = Vec::new();

    let mut idx = 0usize;
    while idx < lines.len() {
        let line = lines[idx];
        if let Some(attrs_raw) = line.strip_prefix("#EXT-X-MEDIA:") {
            let attrs = parse_m3u8_attributes(attrs_raw);
            let media_type = m3u8_attr(&attrs, "TYPE");
            let uri = m3u8_attr(&attrs, "URI").filter(|u| is_http_url(u));
            if media_type.is_some_and(|t| t.eq_ignore_ascii_case("AUDIO")) {
                if let Some(uri) = uri {
                    let group_id = m3u8_attr(&attrs, "GROUP-ID")
                        .unwrap_or_default()
                        .to_string();
                    let is_default =
                        m3u8_attr(&attrs, "DEFAULT").is_some_and(|v| v.eq_ignore_ascii_case("YES"));
                    let is_autoselect = m3u8_attr(&attrs, "AUTOSELECT")
                        .is_some_and(|v| v.eq_ignore_ascii_case("YES"));
                    let quality_rank = audio_variant_score(&group_id, uri);
                    audio_tracks.push(HlsAudioTrack {
                        group_id,
                        uri: uri.to_string(),
                        is_default,
                        is_autoselect,
                        quality_rank,
                    });
                }
            }
        } else if let Some(attrs_raw) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            let uri_line = lines[(idx + 1)..]
                .iter()
                .copied()
                .find(|next| !next.is_empty() && !next.starts_with('#'));
            if let Some(uri) = uri_line.filter(|u| is_http_url(u)) {
                let attrs = parse_m3u8_attributes(attrs_raw);
                let bandwidth = m3u8_attr(&attrs, "BANDWIDTH")
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(0);
                let height = m3u8_attr(&attrs, "RESOLUTION")
                    .and_then(parse_resolution_height)
                    .unwrap_or(0);
                let codecs = m3u8_attr(&attrs, "CODECS").unwrap_or_default();
                let non_av1 = !codecs.to_ascii_lowercase().contains("av01");
                let audio_group = m3u8_attr(&attrs, "AUDIO")
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                video_variants.push(HlsVideoVariant {
                    uri: uri.to_string(),
                    height,
                    bandwidth,
                    non_av1,
                    audio_group,
                });
            }
        }
        idx += 1;
    }

    let best_audio = |group_filter: Option<&str>| -> Option<&HlsAudioTrack> {
        audio_tracks
            .iter()
            .filter(|t| group_filter.is_none_or(|g| t.group_id == g))
            .max_by_key(|t| (t.is_default, t.is_autoselect, t.quality_rank))
    };

    match kind {
        StreamMediaKind::Audio => best_audio(None).map(|audio| (audio.uri.clone(), None)),
        StreamMediaKind::Video => {
            if let Some(video) = video_variants.iter().max_by_key(|v| {
                let (within_cap, height_score) = video_height_rank(v.height, max_height);
                (within_cap, v.non_av1, height_score, v.bandwidth)
            }) {
                let matched_audio = video
                    .audio_group
                    .as_deref()
                    .and_then(|grp| best_audio(Some(grp)))
                    .or_else(|| best_audio(None))
                    .map(|a| a.uri.clone());
                Some((video.uri.clone(), matched_audio))
            } else {
                best_audio(None).map(|audio| (audio.uri.clone(), None))
            }
        }
    }
}

fn parse_m3u8_attributes(raw: &str) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    let mut start = 0usize;
    let mut in_quotes = false;
    let bytes = raw.as_bytes();
    for i in 0..=bytes.len() {
        let is_end = i == bytes.len();
        if !is_end {
            if bytes[i] == b'"' {
                in_quotes = !in_quotes;
                continue;
            }
            if bytes[i] != b',' || in_quotes {
                continue;
            }
        }
        let token = raw[start..i].trim();
        if let Some((key, val)) = token.split_once('=') {
            let key = key.trim().to_ascii_uppercase();
            let val = val.trim();
            let unquoted = val
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .unwrap_or(val)
                .to_string();
            pairs.push((key, unquoted));
        }
        start = i + 1;
    }
    pairs
}

fn m3u8_attr<'a>(attrs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.as_str())
}

fn parse_resolution_height(res: &str) -> Option<u32> {
    let (_, h) = res.split_once(['x', 'X'])?;
    h.trim().parse::<u32>().ok()
}

fn audio_variant_score(group_id: &str, uri: &str) -> u32 {
    let itag = group_id
        .trim()
        .parse::<u32>()
        .ok()
        .or_else(|| extract_path_itag(uri))
        .unwrap_or(0);
    match itag {
        251 => 400,
        234 => 350,
        140 => 300,
        250 => 200,
        249 => 150,
        233 => 100,
        139 => 80,
        other => other.min(90),
    }
}

fn extract_path_itag(uri: &str) -> Option<u32> {
    let (_, after) = uri.split_once("/itag/")?;
    let num_part = after.split('/').next()?;
    num_part.parse::<u32>().ok()
}

fn url_has_epbp_flag(url: &str) -> bool {
    if let Some((_, query)) = url.split_once('?') {
        let query_no_frag = query.split('#').next().unwrap_or(query);
        for pair in query_no_frag.split('&') {
            if pair.eq_ignore_ascii_case("epbp=1") {
                return true;
            }
        }
    }
    let path_only = url.split(['?', '#']).next().unwrap_or(url);
    let mut segments = path_only.split('/');
    while let Some(seg) = segments.next() {
        if seg.eq_ignore_ascii_case("epbp") && segments.next() == Some("1") {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::{HttpBytesResponse, HttpResponse};
    use std::collections::VecDeque;

    struct QueueMockTransport {
        responses: Mutex<VecDeque<Result<HttpResponse, SourceError>>>,
        bytes_responses: Mutex<VecDeque<Result<HttpBytesResponse, SourceError>>>,
        captured_ua: Mutex<Vec<Option<String>>>,
        captured_url: Mutex<Vec<String>>,
        captured_origin: Mutex<Vec<Option<String>>>,
        captured_cookie: Mutex<Vec<Option<String>>>,
        captured_auth: Mutex<Vec<Option<String>>>,
        captured_page_id: Mutex<Vec<Option<String>>>,
        captured_body: Mutex<Vec<String>>,
    }

    impl QueueMockTransport {
        fn new(responses: Vec<Result<HttpResponse, SourceError>>) -> Self {
            Self {
                responses: Mutex::new(VecDeque::from(responses)),
                bytes_responses: Mutex::new(VecDeque::new()),
                captured_ua: Mutex::new(Vec::new()),
                captured_url: Mutex::new(Vec::new()),
                captured_origin: Mutex::new(Vec::new()),
                captured_cookie: Mutex::new(Vec::new()),
                captured_auth: Mutex::new(Vec::new()),
                captured_page_id: Mutex::new(Vec::new()),
                captured_body: Mutex::new(Vec::new()),
            }
        }

        fn with_bytes(
            responses: Vec<Result<HttpResponse, SourceError>>,
            bytes_responses: Vec<Result<HttpBytesResponse, SourceError>>,
        ) -> Self {
            Self {
                responses: Mutex::new(VecDeque::from(responses)),
                bytes_responses: Mutex::new(VecDeque::from(bytes_responses)),
                captured_ua: Mutex::new(Vec::new()),
                captured_url: Mutex::new(Vec::new()),
                captured_origin: Mutex::new(Vec::new()),
                captured_cookie: Mutex::new(Vec::new()),
                captured_auth: Mutex::new(Vec::new()),
                captured_page_id: Mutex::new(Vec::new()),
                captured_body: Mutex::new(Vec::new()),
            }
        }
    }

    impl HttpTransport for QueueMockTransport {
        fn post_json(
            &self,
            url: &str,
            headers: &[(&str, &str)],
            body: &str,
        ) -> Result<HttpResponse, SourceError> {
            let find_header = |name: &str| {
                headers
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(name))
                    .map(|(_, v)| (*v).to_string())
            };
            self.captured_ua
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(find_header("user-agent"));
            self.captured_url
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(url.to_string());
            self.captured_origin
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(find_header("origin"));
            self.captured_cookie
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(find_header("cookie"));
            self.captured_auth
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(find_header("authorization"));
            self.captured_page_id
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(find_header("x-goog-pageid"));
            self.captured_body
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(body.to_string());
            self.responses
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .pop_front()
                .unwrap_or_else(|| Err(SourceError::Http("unexpected extra request".to_string())))
        }

        fn get_bytes(
            &self,
            _url: &str,
            _headers: &[(&str, &str)],
        ) -> Result<HttpBytesResponse, SourceError> {
            self.bytes_responses
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .pop_front()
                .unwrap_or_else(|| Err(SourceError::Http("unused in stream tests".to_string())))
        }
    }

    #[test]
    fn selects_best_audio_prefers_default_track_opus_and_premium_bitrate() {
        let payload = json!({
            "playabilityStatus": { "status": "OK" },
            "videoDetails": { "lengthSeconds": "254" },
            "streamingData": {
                "expiresInSeconds": "21540",
                "adaptiveFormats": [
                    {
                        "itag": 251,
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "averageBitrate": 140000,
                        "signatureCipher": "s=enc"
                    },
                    {
                        "itag": 251,
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "averageBitrate": 145000,
                        "drmFamilies": ["WIDEVINE"],
                        "url": "https://rr1.googlevideo.com/drm_should_skip"
                    },
                    {
                        "itag": 140,
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "averageBitrate": 129000,
                        "audioTrack": { "audioIsDefault": true },
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=140&expire=1700003600"
                    },
                    {
                        "itag": 251,
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "averageBitrate": 135000,
                        "audioTrack": { "audioIsDefault": true },
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=251&expire=1700003600"
                    },
                    {
                        "itag": 250,
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "averageBitrate": 240000,
                        "audioTrack": { "audioIsDefault": false },
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=250-dub"
                    }
                ]
            }
        });

        let stream = parse_innertube_player_response(
            "HOxWN893k9k",
            &payload,
            StreamMediaKind::Audio,
            "ANDROID_VR",
            "vr-ua",
            false,
        )
        .expect("select opus 251 over aac 140");
        assert_eq!(stream.itag, Some(251));
        assert!(stream.stream_url.contains("itag=251"));
        assert_eq!(stream.duration_secs, Some(254.0));
        assert_eq!(stream.expires_in_secs, Some(21540));

        // Now add Premium AAC 141 (~256 kbps), which beats Opus 251 (~135 kbps * 1.15 = 155k).
        let mut premium_payload = payload;
        premium_payload["streamingData"]["adaptiveFormats"]
            .as_array_mut()
            .expect("adaptive array")
            .push(json!({
                "itag": 141,
                "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                "averageBitrate": 256000,
                "audioTrack": { "audioIsDefault": true },
                "url": "https://rr1.googlevideo.com/videoplayback?itag=141"
            }));

        let prem = parse_innertube_player_response(
            "HOxWN893k9k",
            &premium_payload,
            StreamMediaKind::Audio,
            "ANDROID_VR",
            "vr-ua",
            false,
        )
        .expect("select premium 141");
        assert_eq!(prem.itag, Some(141));
        assert_eq!(prem.bitrate, Some(256000));
    }

    #[test]
    fn selects_best_video_under_1080p_avoiding_av1_and_pairs_audio() {
        let payload = json!({
            "playabilityStatus": { "status": "OK" },
            "streamingData": {
                "adaptiveFormats": [
                    {
                        "itag": 313,
                        "mimeType": "video/webm; codecs=\"vp9\"",
                        "height": 2160,
                        "bitrate": 12000000,
                        "url": "https://rr1.googlevideo.com/video_4k"
                    },
                    {
                        "itag": 399,
                        "mimeType": "video/mp4; codecs=\"av01.0.08M.08\"",
                        "height": 1080,
                        "bitrate": 3200000,
                        "url": "https://rr1.googlevideo.com/video_1080_av1"
                    },
                    {
                        "itag": 137,
                        "mimeType": "video/mp4; codecs=\"avc1.640028\"",
                        "height": 1080,
                        "bitrate": 2800000,
                        "url": "https://rr1.googlevideo.com/video_1080_avc"
                    },
                    {
                        "itag": 251,
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "averageBitrate": 140000,
                        "url": "https://rr1.googlevideo.com/audio_opus"
                    }
                ]
            }
        });

        let video = parse_innertube_player_response(
            "TESTVIDEO01",
            &payload,
            StreamMediaKind::Video,
            "ANDROID_VR",
            "vr-ua",
            false,
        )
        .expect("video stream");
        assert_eq!(video.itag, Some(137));
        assert_eq!(
            video.stream_url,
            "https://rr1.googlevideo.com/video_1080_avc"
        );
        assert_eq!(
            video.audio_url.as_deref(),
            Some("https://rr1.googlevideo.com/audio_opus")
        );
        assert!(!video.is_hls);
    }

    #[test]
    fn fetches_visitor_data_once_and_resolves_visionos_hls_for_subsequent_tracks() {
        let visitor_resp = json!({
            "responseContext": {
                "visitorData": "CgtTESTVISITOR123"
            }
        });
        let visionos_hls = |dur: &str, path_id: &str| {
            json!({
                "playabilityStatus": { "status": "OK" },
                "videoDetails": { "lengthSeconds": dur },
                "streamingData": {
                    "expiresInSeconds": "21600",
                    "hlsManifestUrl": format!(
                        "https://manifest.googlevideo.com/api/manifest/hls_variant/expire/1700003600/id/{path_id}/file/index.m3u8"
                    )
                }
            })
        };

        let transport = QueueMockTransport::new(vec![
            Ok(HttpResponse {
                status: 200,
                body: visitor_resp.to_string(),
            }),
            Ok(HttpResponse {
                status: 200,
                body: visionos_hls("254", "HOxWN893k9k").to_string(),
            }),
            Ok(HttpResponse {
                status: 200,
                body: visionos_hls("213", "dQw4w9WgXcQ").to_string(),
            }),
        ]);
        let client = InnerTubeStreamClient::with_transport(transport, Duration::ZERO);

        let s1 = client
            .resolve_stream("HOxWN893k9k", StreamMediaKind::Audio)
            .expect("resolve 1st track via VISIONOS_HLS");
        assert_eq!(s1.client_name, "VISIONOS_HLS");
        assert!(s1.is_hls);
        assert!(s1.stream_url.contains("HOxWN893k9k"));
        assert_eq!(client.network_requests(), 2);

        let s2 = client
            .resolve_stream("dQw4w9WgXcQ", StreamMediaKind::Audio)
            .expect("resolve 2nd track reusing cached visitorData");
        assert_eq!(s2.client_name, "VISIONOS_HLS");
        assert!(s2.stream_url.contains("dQw4w9WgXcQ"));
        assert_eq!(client.network_requests(), 3);
    }

    #[test]
    fn falls_back_from_ios_login_required_to_android_vr_without_poisoning_cooldown() {
        let ios_login_required = json!({
            "playabilityStatus": {
                "status": "LOGIN_REQUIRED",
                "reason": "Sign in to confirm you’re not a bot"
            }
        });
        let android_direct = json!({
            "playabilityStatus": { "status": "OK" },
            "videoDetails": { "lengthSeconds": "212" },
            "streamingData": {
                "expiresInSeconds": "21600",
                "adaptiveFormats": [
                    {
                        "itag": 251,
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "averageBitrate": 142000,
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=251&expire=1700003600"
                    }
                ]
            }
        });

        let transport = QueueMockTransport::new(vec![
            Ok(HttpResponse {
                status: 500,
                body: "visitor_id temporarily unavailable".to_string(),
            }),
            Ok(HttpResponse {
                status: 200,
                body: ios_login_required.to_string(),
            }),
            Ok(HttpResponse {
                status: 200,
                body: android_direct.to_string(),
            }),
        ]);
        let client = InnerTubeStreamClient::with_transport(transport, Duration::ZERO);
        let stream = client
            .resolve_stream("dQw4w9WgXcQ", StreamMediaKind::Audio)
            .expect("fallback from per-client LOGIN_REQUIRED to ANDROID_VR");

        assert_eq!(client.network_requests(), 3);
        assert!(!stream.is_hls);
        assert_eq!(stream.client_name, "ANDROID_VR");
        assert_eq!(stream.itag, Some(251));
        assert_eq!(stream.duration_secs, Some(212.0));
        assert!(!client.is_rate_limited());
    }

    #[test]
    fn uses_ios_hls_manifest_when_adaptive_formats_are_cipher_only() {
        let ios_cipher_plus_hls = json!({
            "playabilityStatus": { "status": "OK" },
            "videoDetails": { "lengthSeconds": "212" },
            "streamingData": {
                "expiresInSeconds": "21600",
                "hlsManifestUrl": "https://manifest.googlevideo.com/api/manifest/hls_playlist/expire/1700003600/index.m3u8",
                "adaptiveFormats": [
                    {
                        "itag": 251,
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "signatureCipher": "s=cipher_only"
                    }
                ]
            }
        });

        let transport = QueueMockTransport::new(vec![
            Ok(HttpResponse {
                status: 500,
                body: "visitor_id temporarily unavailable".to_string(),
            }),
            Ok(HttpResponse {
                status: 200,
                body: ios_cipher_plus_hls.to_string(),
            }),
        ]);
        let client = InnerTubeStreamClient::with_transport(transport, Duration::ZERO);
        let stream = client
            .resolve_stream("dQw4w9WgXcQ", StreamMediaKind::Audio)
            .expect("fallback to IOS HLS manifest");

        assert_eq!(client.network_requests(), 2);
        assert!(stream.is_hls);
        assert_eq!(stream.client_name, "IOS_HLS");
        assert!(stream.stream_url.ends_with("/index.m3u8"));
        assert!(stream.user_agent.contains("com.google.ios.youtube"));
    }

    #[test]
    fn stops_immediately_and_enters_cooldown_on_429_or_bot_check() {
        let transport_429 = QueueMockTransport::new(vec![Ok(HttpResponse {
            status: 429,
            body: "Too Many Requests".to_string(),
        })]);
        let client_429 = InnerTubeStreamClient::with_transport(transport_429, Duration::ZERO);
        let err1 = client_429
            .resolve_stream("HOxWN893k9k", StreamMediaKind::Audio)
            .expect_err("429 stops immediately");
        assert!(matches!(err1, SourceError::RateLimited));
        assert_eq!(client_429.network_requests(), 1);

        let err2 = client_429
            .resolve_stream("dQw4w9WgXcQ", StreamMediaKind::Audio)
            .expect_err("cooldown skips network");
        assert!(matches!(err2, SourceError::RateLimited));
        assert_eq!(client_429.network_requests(), 1);

        let transport_html = QueueMockTransport::new(vec![Ok(HttpResponse {
            status: 200,
            body: "<html><body>https://www.google.com/sorry/index CAPTCHA required</body></html>"
                .to_string(),
        })]);
        let client_html = InnerTubeStreamClient::with_transport(transport_html, Duration::ZERO);
        let err3 = client_html
            .resolve_stream("HOxWN893k9k", StreamMediaKind::Audio)
            .expect_err("HTML captcha challenge stops immediately");
        assert!(matches!(err3, SourceError::BlockedByChallenge(_)));
        assert_eq!(client_html.network_requests(), 1);
        assert!(client_html.is_rate_limited());
    }

    #[test]
    fn selects_highest_audio_and_1080p_video_variants_from_hls_master_manifest() {
        let master = "\
#EXTM3U
#EXT-X-MEDIA:URI=\"https://manifest.googlevideo.com/api/manifest/hls_playlist/itag/233/playlist/index.m3u8\",TYPE=AUDIO,GROUP-ID=\"233\",NAME=\"Default\",DEFAULT=YES,AUTOSELECT=YES
#EXT-X-MEDIA:URI=\"https://manifest.googlevideo.com/api/manifest/hls_playlist/itag/234/playlist/index.m3u8\",TYPE=AUDIO,GROUP-ID=\"234\",NAME=\"Default\",DEFAULT=YES,AUTOSELECT=YES
#EXT-X-STREAM-INF:BANDWIDTH=6500000,CODECS=\"avc1.640028\",RESOLUTION=1920x1080,AUDIO=\"234\"
https://manifest.googlevideo.com/api/manifest/hls_playlist/itag/270/playlist/index.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=12000000,CODECS=\"av01.0.12M.08\",RESOLUTION=3840x2160,AUDIO=\"234\"
https://manifest.googlevideo.com/api/manifest/hls_playlist/itag/401/playlist/index.m3u8
";

        let audio = select_hls_media_variant(master, StreamMediaKind::Audio)
            .expect("select highest audio track");
        assert_eq!(
            audio.0,
            "https://manifest.googlevideo.com/api/manifest/hls_playlist/itag/234/playlist/index.m3u8"
        );
        assert_eq!(audio.1, None);

        let video = select_hls_media_variant(master, StreamMediaKind::Video)
            .expect("select 1080p non-AV1 video with paired audio");
        assert_eq!(
            video.0,
            "https://manifest.googlevideo.com/api/manifest/hls_playlist/itag/270/playlist/index.m3u8"
        );
        assert_eq!(
            video.1.as_deref(),
            Some(
                "https://manifest.googlevideo.com/api/manifest/hls_playlist/itag/234/playlist/index.m3u8"
            )
        );

        let visionos_payload = json!({
            "playabilityStatus": { "status": "OK" },
            "videoDetails": { "lengthSeconds": "210" },
            "streamingData": {
                "expiresInSeconds": "21540",
                "hlsManifestUrl": "https://manifest.googlevideo.com/api/manifest/hls_variant/id/test/index.m3u8"
            }
        });
        let transport = QueueMockTransport::with_bytes(
            vec![
                Ok(HttpResponse {
                    status: 200,
                    body: json!({
                        "responseContext": { "visitorData": "CgtUZXN0VmlzaXRvcg%3D%3D" }
                    })
                    .to_string(),
                }),
                Ok(HttpResponse {
                    status: 200,
                    body: visionos_payload.to_string(),
                }),
            ],
            vec![Ok(HttpBytesResponse {
                status: 200,
                bytes: master.as_bytes().to_vec(),
            })],
        );
        let client = InnerTubeStreamClient::with_transport(transport, Duration::ZERO);
        let resolved = client
            .resolve_stream("HOxWN893k9k", StreamMediaKind::Audio)
            .expect("resolve VISIONOS and extract single audio playlist");
        assert_eq!(resolved.client_name, "VISIONOS_HLS");
        assert_eq!(
            resolved.stream_url,
            "https://manifest.googlevideo.com/api/manifest/hls_playlist/itag/234/playlist/index.m3u8"
        );
        assert_eq!(resolved.audio_url, None);
    }

    #[test]
    fn skips_broken_epbp_visionos_hls_stream_so_caller_falls_back_to_yt_dlp() {
        let epbp_master = "\
#EXTM3U
#EXT-X-MEDIA:URI=\"https://manifest.googlevideo.com/api/manifest/hls_playlist/itag/234/epbp/1/playlist/index.m3u8\",TYPE=AUDIO,GROUP-ID=\"234\",NAME=\"Default\",DEFAULT=YES,AUTOSELECT=YES
#EXT-X-STREAM-INF:BANDWIDTH=130000,CODECS=\"mp4a.40.2\",AUDIO=\"234\"
https://manifest.googlevideo.com/api/manifest/hls_playlist/itag/234/epbp/1/playlist/index.m3u8
";
        let visionos_payload = json!({
            "playabilityStatus": { "status": "OK" },
            "videoDetails": { "lengthSeconds": "208" },
            "streamingData": {
                "expiresInSeconds": "21540",
                "hlsManifestUrl": "https://manifest.googlevideo.com/api/manifest/hls_variant/id/w4nihuYVTW0/index.m3u8"
            }
        });
        let transport = QueueMockTransport::with_bytes(
            vec![
                Ok(HttpResponse {
                    status: 200,
                    body: json!({
                        "responseContext": { "visitorData": "CgtUZXN0VmlzaXRvcg%3D%3D" }
                    })
                    .to_string(),
                }),
                Ok(HttpResponse {
                    status: 200,
                    body: visionos_payload.to_string(),
                }),
            ],
            vec![Ok(HttpBytesResponse {
                status: 200,
                bytes: epbp_master.as_bytes().to_vec(),
            })],
        );
        let client = InnerTubeStreamClient::with_transport(transport, Duration::ZERO);
        let err = client
            .resolve_stream("w4nihuYVTW0", StreamMediaKind::Audio)
            .expect_err("epbp=1 HLS sub-playlist should defer immediately to fallback");
        assert!(matches!(err, SourceError::Parse(msg) if msg.contains("epbp=1")));
        // Should not waste requests on IOS / ANDROID_VR after VISIONOS yields epbp=1 HLS.
        assert_eq!(client.network_requests(), 2);

        assert!(url_has_epbp_flag(
            "https://rr1.googlevideo.com/videoplayback?itag=251&epbp=1&expire=1700"
        ));
        assert!(!url_has_epbp_flag(
            "https://rr1.googlevideo.com/videoplayback?itag=251&epbp=10"
        ));
        assert!(!url_has_epbp_flag(
            "https://manifest.googlevideo.com/api/manifest/hls_playlist/itag/234/epbp/0/index.m3u8"
        ));
    }

    #[test]
    fn prefers_visionos_direct_adaptive_formats_over_hls_and_falls_back_to_ios_producer() {
        let visitor_resp = json!({
            "responseContext": { "visitorData": "CgtUZXN0VmlzaXRvcg%3D%3D" }
        });
        let visionos_both = json!({
            "playabilityStatus": { "status": "OK" },
            "videoDetails": { "lengthSeconds": "208" },
            "streamingData": {
                "expiresInSeconds": "21540",
                "hlsManifestUrl": "https://manifest.googlevideo.com/api/manifest/hls_variant/id/w4nihuYVTW0/index.m3u8",
                "adaptiveFormats": [
                    {
                        "itag": 251,
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "averageBitrate": 135000,
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=251&c=VISIONOS&epbp=1"
                    }
                ]
            }
        });
        let transport_direct = QueueMockTransport::new(vec![
            Ok(HttpResponse {
                status: 200,
                body: visitor_resp.to_string(),
            }),
            Ok(HttpResponse {
                status: 200,
                body: visionos_both.to_string(),
            }),
        ]);
        let client_direct = InnerTubeStreamClient::with_transport(transport_direct, Duration::ZERO);
        let direct = client_direct
            .resolve_stream("w4nihuYVTW0", StreamMediaKind::Audio)
            .expect("VISIONOS should choose direct adaptive itag 251 over HLS");
        assert!(!direct.is_hls);
        assert_eq!(direct.client_name, "VISIONOS");
        assert_eq!(direct.itag, Some(251));
        assert_eq!(client_direct.network_requests(), 2);

        // When VISIONOS fails playability, IOS_PRODUCER serves direct AAC itag 140.
        let visionos_refused = json!({
            "playabilityStatus": { "status": "UNPLAYABLE", "reason": "Video unavailable" }
        });
        let ios_producer_ok = json!({
            "playabilityStatus": { "status": "OK" },
            "videoDetails": { "lengthSeconds": "208" },
            "streamingData": {
                "expiresInSeconds": "21540",
                "adaptiveFormats": [
                    {
                        "itag": 140,
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "averageBitrate": 129000,
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=140&c=IOS_PRODUCER&epbp=1"
                    }
                ]
            }
        });
        let transport_fb = QueueMockTransport::new(vec![
            Ok(HttpResponse {
                status: 200,
                body: visitor_resp.to_string(),
            }),
            Ok(HttpResponse {
                status: 200,
                body: visionos_refused.to_string(),
            }),
            Ok(HttpResponse {
                status: 200,
                body: ios_producer_ok.to_string(),
            }),
        ]);
        let client_fb = InnerTubeStreamClient::with_transport(transport_fb, Duration::ZERO);
        let fb_stream = client_fb
            .resolve_stream("KIDS_TRACK1", StreamMediaKind::Audio)
            .expect("IOS_PRODUCER fallback should succeed");
        assert!(!fb_stream.is_hls);
        assert_eq!(fb_stream.client_name, "IOS_PRODUCER");
        assert_eq!(fb_stream.itag, Some(140));
        assert_eq!(client_fb.network_requests(), 3);
    }

    #[test]
    fn high_quality_toggle_selects_256k_premium_vs_128k_standard_audio() {
        let payload = json!({
            "playabilityStatus": { "status": "OK" },
            "videoDetails": { "lengthSeconds": "215" },
            "streamingData": {
                "expiresInSeconds": "21540",
                "adaptiveFormats": [
                    {
                        "itag": 140,
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "averageBitrate": 129000,
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=140"
                    },
                    {
                        "itag": 251,
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "averageBitrate": 145000,
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=251"
                    },
                    {
                        "itag": 141,
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "averageBitrate": 256000,
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=141"
                    },
                    {
                        "itag": 774,
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "averageBitrate": 256000,
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=774"
                    }
                ]
            }
        });

        let hq = parse_innertube_player_response_with_quality(
            "HQ123",
            &payload,
            StreamMediaKind::Audio,
            "VISIONOS",
            "ua",
            false,
            true,
        )
        .expect("high quality parse");
        assert_eq!(hq.itag, Some(774));
        assert_eq!(hq.bitrate, Some(256000));

        let std = parse_innertube_player_response_with_quality(
            "HQ123",
            &payload,
            StreamMediaKind::Audio,
            "VISIONOS",
            "ua",
            false,
            false,
        )
        .expect("standard quality parse");
        assert_eq!(std.itag, Some(251));
        assert_eq!(std.bitrate, Some(145000));
    }

    #[test]
    fn high_quality_with_auth_injects_cookie_and_sapisidhash_headers() {
        let visitor_resp = json!({
            "responseContext": { "visitorData": "CgtUZXN0VmlzaXRvcg%3D%3D" }
        });
        let player_resp = json!({
            "playabilityStatus": { "status": "OK" },
            "videoDetails": { "lengthSeconds": "200" },
            "streamingData": {
                "expiresInSeconds": "21540",
                "adaptiveFormats": [
                    {
                        "itag": 251,
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "averageBitrate": 140000,
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=251"
                    },
                    {
                        "itag": 141,
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "averageBitrate": 256000,
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=141"
                    }
                ]
            }
        });
        let netscape = "\
.youtube.com\tTRUE\t/\tTRUE\t2147483647\tSAPISID\tsecret-sapisid
.youtube.com\tTRUE\t/\tTRUE\t2147483647\tSID\tsecret-sid
";
        let cookies = AuthCookies::from_netscape_text(netscape).expect("valid cookies");
        let transport = QueueMockTransport::new(vec![
            Ok(HttpResponse {
                status: 200,
                body: player_resp.to_string(),
            }),
            Ok(HttpResponse {
                status: 200,
                body: visitor_resp.to_string(),
            }),
            Ok(HttpResponse {
                status: 200,
                body: player_resp.to_string(),
            }),
        ]);
        let client = InnerTubeStreamClient::with_transport(transport, Duration::ZERO);
        client.set_auth_cookies(Some(cookies));

        // With high_quality = true, Cookie + Authorization: SAPISIDHASH are sent on /player.
        client.set_high_quality(true);
        let hq = client
            .resolve_stream("PREM1", StreamMediaKind::Audio)
            .expect("hq stream");
        assert_eq!(hq.itag, Some(141));

        // With high_quality = false, auth headers are omitted and 140k stream is picked.
        client.set_high_quality(false);
        let std = client
            .resolve_stream("PREM1", StreamMediaKind::Audio)
            .expect("standard stream");
        assert_eq!(std.itag, Some(251));

        let sent_cookies = client
            .transport
            .captured_cookie
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let sent_auth = client
            .transport
            .captured_auth
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let sent_urls = client
            .transport
            .captured_url
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let sent_origins = client
            .transport
            .captured_origin
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        assert_eq!(sent_cookies.len(), 3);
        // [0] = WEB_REMIX Premium request with Cookie + SAPISIDHASH.
        assert_eq!(sent_urls[0], YTM_PLAYER_URL);
        assert_eq!(sent_origins[0].as_deref(), Some(YTM_ORIGIN));
        assert!(sent_cookies[0]
            .as_deref()
            .is_some_and(|c| c.contains("SAPISID=secret-sapisid")));
        assert!(sent_auth[0]
            .as_deref()
            .is_some_and(|a| a.starts_with("SAPISIDHASH ")));
        // [1] = visitor_id, [2] = anonymous VISIONOS when high_quality = false.
        assert!(sent_cookies[1].is_none());
        assert!(sent_cookies[2].is_none());
        assert!(sent_auth[2].is_none());
    }

    #[test]
    fn resolve_video_stream_respects_max_height_and_skips_epbp_hls_profiles() {
        let m3u8_master = "\
#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=800000,RESOLUTION=640x360,CODECS=\"avc1.4d401e\"
https://manifest.googlevideo.com/360.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=1500000,RESOLUTION=854x480,CODECS=\"avc1.4d401f\"
https://manifest.googlevideo.com/480.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=3500000,RESOLUTION=1920x1080,CODECS=\"avc1.640028\"
https://manifest.googlevideo.com/1080.m3u8
";
        let (picked_480, _) =
            select_hls_media_variant_for_height(m3u8_master, StreamMediaKind::Video, 480)
                .expect("hls 480p variant");
        assert!(picked_480.ends_with("/480.m3u8"));

        let visitor_resp = json!({
            "responseContext": { "visitorData": "CgtUZXN0VmlzaXRvcg%3D%3D" }
        });
        let epbp_hls_master = "\
#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=1500000,RESOLUTION=1280x720,CODECS=\"avc1.4d401f\"
https://rr1.googlevideo.com/videoplayback?epbp=1&id=bad
";
        let visionos_epbp_hls = json!({
            "playabilityStatus": { "status": "OK" },
            "videoDetails": { "lengthSeconds": "200" },
            "streamingData": {
                "expiresInSeconds": "21540",
                "hlsManifestUrl": "https://manifest.googlevideo.com/master_bad.m3u8"
            }
        });
        let ios_producer_direct_video = json!({
            "playabilityStatus": { "status": "OK" },
            "videoDetails": { "lengthSeconds": "200" },
            "streamingData": {
                "expiresInSeconds": "21540",
                "adaptiveFormats": [
                    {
                        "itag": 140,
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "averageBitrate": 129000,
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=140"
                    },
                    {
                        "itag": 135,
                        "mimeType": "video/mp4; codecs=\"avc1.4d401f\"",
                        "height": 480,
                        "bitrate": 900000,
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=135"
                    },
                    {
                        "itag": 137,
                        "mimeType": "video/mp4; codecs=\"avc1.640028\"",
                        "height": 1080,
                        "bitrate": 3200000,
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=137"
                    }
                ]
            }
        });
        let transport = QueueMockTransport::with_bytes(
            vec![
                Ok(HttpResponse {
                    status: 200,
                    body: visitor_resp.to_string(),
                }),
                Ok(HttpResponse {
                    status: 200,
                    body: visionos_epbp_hls.to_string(),
                }),
                Ok(HttpResponse {
                    status: 200,
                    body: ios_producer_direct_video.to_string(),
                }),
            ],
            vec![Ok(HttpBytesResponse {
                status: 200,
                bytes: epbp_hls_master.as_bytes().to_vec(),
            })],
        );
        let client = InnerTubeStreamClient::with_transport(transport, Duration::ZERO);
        let stream = client
            .resolve_video_stream("VID480", 480)
            .expect("should skip VISIONOS epbp=1 HLS and use IOS_PRODUCER 480p");
        assert_eq!(stream.client_name, "IOS_PRODUCER");
        assert_eq!(stream.itag, Some(135));
    }

    #[test]
    fn resolve_video_fmp4_picks_tallest_h264_30fps_within_cap_and_keeps_visionos_epbp() {
        let visitor_resp = json!({
            "responseContext": { "visitorData": "CgtUZXN0VmlzaXRvcg%3D%3D" }
        });
        let player_resp = json!({
            "playabilityStatus": { "status": "OK" },
            "videoDetails": { "lengthSeconds": "200" },
            "streamingData": {
                "expiresInSeconds": "21540",
                "adaptiveFormats": [
                    {
                        "itag": 298,
                        "mimeType": "video/mp4; codecs=\"avc1.4D4020\"",
                        "width": 1280,
                        "height": 720,
                        "fps": 60,
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=298&c=VISIONOS&epbp=1",
                        "initRange": { "start": "0", "end": "740" },
                        "indexRange": { "start": "741", "end": "1999" }
                    },
                    {
                        "itag": 136,
                        "mimeType": "video/mp4; codecs=\"avc1.4D401F\"",
                        "width": 1280,
                        "height": 720,
                        "fps": 30,
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=136&c=VISIONOS&epbp=1",
                        "initRange": { "start": "0", "end": "738" },
                        "indexRange": { "start": "739", "end": "1950" }
                    },
                    {
                        "itag": 137,
                        "mimeType": "video/mp4; codecs=\"avc1.640028\"",
                        "width": 1920,
                        "height": 1080,
                        "fps": 30,
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=137&c=VISIONOS&epbp=1",
                        "initRange": { "start": "0", "end": "742" },
                        "indexRange": { "start": "743", "end": "2050" }
                    },
                    {
                        "itag": 398,
                        "mimeType": "video/mp4; codecs=\"av01.0.05M.08\"",
                        "width": 1280,
                        "height": 720,
                        "fps": 30,
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=398&c=VISIONOS",
                        "initRange": { "start": "0", "end": "700" },
                        "indexRange": { "start": "701", "end": "1800" }
                    }
                ]
            }
        });
        let transport = QueueMockTransport::new(vec![
            Ok(HttpResponse {
                status: 200,
                body: visitor_resp.to_string(),
            }),
            Ok(HttpResponse {
                status: 200,
                body: player_resp.to_string(),
            }),
            Ok(HttpResponse {
                status: 200,
                body: player_resp.to_string(),
            }),
        ]);
        let client = InnerTubeStreamClient::with_transport(transport, Duration::ZERO);
        let fmp4 = client
            .resolve_video_fmp4("FMP4TEST", 720)
            .expect("should pick 720p30 avc1 itag 136");
        assert_eq!(fmp4.client_name, "VISIONOS");
        assert_eq!(fmp4.itag, Some(136));
        assert_eq!(fmp4.width, 1280);
        assert_eq!(fmp4.height, 720);
        assert_eq!(fmp4.init_end, 738);
        assert_eq!(fmp4.index, (739, 1950));
    }

    #[test]
    fn audio_resolve_caches_fmp4_video_streams_for_zero_http_video_lookup() {
        let visitor_resp = json!({
            "responseContext": { "visitorData": "CgtUZXN0VmlzaXRvcg%3D%3D" }
        });
        let player_resp = json!({
            "playabilityStatus": { "status": "OK" },
            "videoDetails": { "lengthSeconds": "200" },
            "streamingData": {
                "expiresInSeconds": "21540",
                "adaptiveFormats": [
                    {
                        "itag": 251,
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "bitrate": 135000,
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=251&c=VISIONOS"
                    },
                    {
                        "itag": 135,
                        "mimeType": "video/mp4; codecs=\"avc1.4D401F\"",
                        "width": 854,
                        "height": 480,
                        "fps": 30,
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=135&c=VISIONOS",
                        "initRange": { "start": "0", "end": "700" },
                        "indexRange": { "start": "701", "end": "1800" }
                    },
                    {
                        "itag": 136,
                        "mimeType": "video/mp4; codecs=\"avc1.4D401F\"",
                        "width": 1280,
                        "height": 720,
                        "fps": 30,
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=136&c=VISIONOS",
                        "initRange": { "start": "0", "end": "738" },
                        "indexRange": { "start": "739", "end": "1950" }
                    }
                ]
            }
        });
        let transport = QueueMockTransport::new(vec![
            Ok(HttpResponse {
                status: 200,
                body: visitor_resp.to_string(),
            }),
            Ok(HttpResponse {
                status: 200,
                body: player_resp.to_string(),
            }),
            Ok(HttpResponse {
                status: 200,
                body: player_resp.to_string(),
            }),
        ]);
        let client = InnerTubeStreamClient::with_transport(transport, Duration::ZERO);
        let audio = client
            .resolve_stream("CACHEFMP4", StreamMediaKind::Audio)
            .expect("audio stream should resolve");
        assert_eq!(audio.itag, Some(251));
        let reqs_after_audio = client.network_requests();
        assert_eq!(reqs_after_audio, 2);

        let v480 = client
            .resolve_video_fmp4_or_direct("CACHEFMP4", 480)
            .expect("480p video should hit fMP4 cache");
        match v480 {
            ResolvedVideo::Fmp4(s) => {
                assert_eq!(s.height, 480);
                assert_eq!(s.itag, Some(135));
            }
            ResolvedVideo::Direct(_) => panic!("expected Fmp4 variant"),
        }

        let v720 = client
            .resolve_video_fmp4_or_direct("CACHEFMP4", 720)
            .expect("720p video should hit fMP4 cache");
        match v720 {
            ResolvedVideo::Fmp4(s) => {
                assert_eq!(s.height, 720);
                assert_eq!(s.itag, Some(136));
            }
            ResolvedVideo::Direct(_) => panic!("expected Fmp4 variant"),
        }
        assert_eq!(client.network_requests(), reqs_after_audio);
    }

    #[test]
    fn resolve_video_fmp4_or_direct_falls_back_to_direct_in_single_pass() {
        let visitor_resp = json!({
            "responseContext": { "visitorData": "CgtUZXN0VmlzaXRvcg%3D%3D" }
        });
        let player_resp = json!({
            "playabilityStatus": { "status": "OK" },
            "videoDetails": { "lengthSeconds": "200" },
            "streamingData": {
                "expiresInSeconds": "21540",
                "adaptiveFormats": [
                    {
                        "itag": 251,
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "bitrate": 135000,
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=251&c=VISIONOS"
                    },
                    {
                        "itag": 136,
                        "mimeType": "video/mp4; codecs=\"avc1.4D401F\"",
                        "width": 1280,
                        "height": 720,
                        "fps": 30,
                        "bitrate": 1500000,
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=136&c=VISIONOS"
                    }
                ]
            }
        });
        let transport = QueueMockTransport::new(vec![
            Ok(HttpResponse {
                status: 200,
                body: visitor_resp.to_string(),
            }),
            Ok(HttpResponse {
                status: 200,
                body: player_resp.to_string(),
            }),
            Ok(HttpResponse {
                status: 200,
                body: player_resp.to_string(),
            }),
        ]);
        let client = InnerTubeStreamClient::with_transport(transport, Duration::ZERO);
        let resolved = client
            .resolve_video_fmp4_or_direct("NOINIT", 720)
            .expect("should fall back to direct stream in single pass");
        match resolved {
            ResolvedVideo::Direct(d) => {
                assert_eq!(d.itag, Some(136));
                assert_eq!(d.client_name, "VISIONOS");
            }
            ResolvedVideo::Fmp4(_) => panic!("expected Direct fallback when initRange missing"),
        }
        // Single pass across the 4 profiles (1 visitor_id + 4 /player attempts) with zero duplicate fallback pass.
        assert_eq!(client.network_requests(), 5);
    }

    #[test]
    fn resolve_audio_fmp4_selects_256k_vs_128k_and_caches_video_together() {
        let visitor_resp = json!({
            "responseContext": { "visitorData": "CgtUZXN0VmlzaXRvcg%3D%3D" }
        });
        let player_resp = json!({
            "playabilityStatus": { "status": "OK" },
            "videoDetails": { "lengthSeconds": "240" },
            "streamingData": {
                "adaptiveFormats": [
                    {
                        "itag": 140,
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "bitrate": 129800,
                        "audioSampleRate": "44100",
                        "audioChannels": 2,
                        "approxDurationMs": "240120",
                        "initRange": { "start": "0", "end": "720" },
                        "indexRange": { "start": "721", "end": "1480" },
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=140"
                    },
                    {
                        "itag": 141,
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "bitrate": 256400,
                        "audioSampleRate": "44100",
                        "audioChannels": 2,
                        "approxDurationMs": "240120",
                        "initRange": { "start": "0", "end": "720" },
                        "indexRange": { "start": "721", "end": "1480" },
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=141"
                    },
                    {
                        "itag": 136,
                        "mimeType": "video/mp4; codecs=\"avc1.4D401F\"",
                        "width": 1280,
                        "height": 720,
                        "fps": 30,
                        "bitrate": 1500000,
                        "initRange": { "start": "0", "end": "740" },
                        "indexRange": { "start": "741", "end": "1900" },
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=136"
                    }
                ]
            }
        });
        let transport = QueueMockTransport::new(vec![
            Ok(HttpResponse {
                status: 200,
                body: visitor_resp.to_string(),
            }),
            Ok(HttpResponse {
                status: 200,
                body: player_resp.to_string(),
            }),
            Ok(HttpResponse {
                status: 200,
                body: player_resp.to_string(),
            }),
        ]);
        let client = InnerTubeStreamClient::with_transport(transport, Duration::ZERO);

        let hq = client
            .resolve_audio_fmp4("FMP4AUD")
            .expect("should resolve 256k fMP4 AAC audio");
        assert_eq!(hq.itag, Some(141));
        assert_eq!(hq.bitrate, 256_400);
        assert_eq!(hq.sample_rate, 44_100);
        assert_eq!(hq.channels, 2);
        assert_eq!(hq.duration_ms, Some(240_120));
        assert_eq!(client.network_requests(), 2);

        // Video fMP4 cache was warmed by the same /player response (zero extra network calls).
        let video = client
            .resolve_video_fmp4("FMP4AUD", 720)
            .expect("video fMP4 should hit cache");
        assert_eq!(video.itag, Some(136));
        assert_eq!(client.network_requests(), 2);

        // Switching high_quality to false re-resolves and picks standard 128k itag 140.
        client.set_high_quality(false);
        let std_stream = client
            .resolve_audio_fmp4("FMP4AUD")
            .expect("should select standard ~128k AAC audio");
        assert_eq!(std_stream.itag, Some(140));
        assert_eq!(std_stream.bitrate, 129_800);
    }

    #[test]
    fn throttled_visionos_audio_is_skipped_for_later_resolves() {
        let visitor_resp = json!({
            "responseContext": { "visitorData": "CgtUZXN0VmlzaXRvcg%3D%3D" }
        });
        let player_resp = json!({
            "playabilityStatus": { "status": "OK" },
            "videoDetails": { "lengthSeconds": "240" },
            "streamingData": {
                "adaptiveFormats": [
                    {
                        "itag": 140,
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "bitrate": 129800,
                        "audioSampleRate": "44100",
                        "audioChannels": 2,
                        "approxDurationMs": "240120",
                        "initRange": { "start": "0", "end": "720" },
                        "indexRange": { "start": "721", "end": "1480" },
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=140"
                    }
                ]
            }
        });
        let ok = |body: &Value| {
            Ok(HttpResponse {
                status: 200,
                body: body.to_string(),
            })
        };
        let transport = QueueMockTransport::new(vec![
            ok(&visitor_resp),
            ok(&player_resp),
            ok(&player_resp),
            ok(&player_resp),
        ]);
        let client = InnerTubeStreamClient::with_transport(transport, Duration::ZERO);
        client.set_high_quality(false);
        let first = client
            .resolve_audio_fmp4("THROTTLE1")
            .expect("VISIONOS resolves first");
        assert_eq!(first.client_name, "VISIONOS");

        client.mark_visionos_audio_throttled();
        let next = client
            .resolve_audio_fmp4("THROTTLE1")
            .expect("another profile resolves once VISIONOS is throttled");
        assert_ne!(next.client_name, "VISIONOS");

        let excl = client
            .resolve_audio_fmp4_excluding("THROTTLE1", &["VISIONOS", next.client_name])
            .expect("excluding two clients still resolves");
        assert_ne!(excl.client_name, "VISIONOS");
        assert_ne!(excl.client_name, next.client_name);
    }

    #[test]
    fn select_best_audio_fmp4_handles_high_quality_default_track_and_standard_cap() {
        let mk = |itag: u32, bitrate: u64| AudioFmp4Stream {
            url: format!("https://rr1.googlevideo.com/videoplayback?itag={itag}"),
            sample_rate: 44_100,
            channels: 2,
            bitrate,
            duration_ms: Some(200_000),
            init_end: 720,
            index: (721, 1480),
            user_agent: "ua".to_string(),
            client_name: "WEB_REMIX",
            itag: Some(itag),
        };
        let streams = vec![
            (true, mk(140, 129_800)),
            (true, mk(141, 256_400)),
            (false, mk(141, 260_000)),
        ];
        let hq = select_best_audio_fmp4(&streams, true).expect("hq fmp4");
        assert_eq!(hq.itag, Some(141));
        assert_eq!(hq.bitrate, 256_400);

        let std_s = select_best_audio_fmp4(&streams, false).expect("std fmp4");
        assert_eq!(std_s.itag, Some(140));
        assert_eq!(std_s.bitrate, 129_800);

        let only_hq = vec![(true, mk(141, 256_400))];
        let fb = select_best_audio_fmp4(&only_hq, false).expect("fallback to lowest");
        assert_eq!(fb.itag, Some(141));
    }

    #[test]
    fn web_remix_sends_page_id_and_per_track_fallback_does_not_lock_auth() {
        let visitor_resp = json!({
            "responseContext": { "visitorData": "CgtUZXN0VmlzaXRvcg%3D%3D" }
        });
        let std_only_resp = json!({
            "playabilityStatus": { "status": "OK" },
            "videoDetails": { "lengthSeconds": "200" },
            "streamingData": {
                "adaptiveFormats": [
                    {
                        "itag": 140,
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "bitrate": 129800,
                        "audioSampleRate": "44100",
                        "audioChannels": 2,
                        "initRange": { "start": "0", "end": "720" },
                        "indexRange": { "start": "721", "end": "1480" },
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=140"
                    }
                ]
            }
        });
        let premium_resp = json!({
            "playabilityStatus": { "status": "OK" },
            "videoDetails": { "lengthSeconds": "200" },
            "streamingData": {
                "adaptiveFormats": [
                    {
                        "itag": 140,
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "bitrate": 129800,
                        "audioSampleRate": "44100",
                        "audioChannels": 2,
                        "initRange": { "start": "0", "end": "720" },
                        "indexRange": { "start": "721", "end": "1480" },
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=140"
                    },
                    {
                        "itag": 141,
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "bitrate": 256400,
                        "audioSampleRate": "44100",
                        "audioChannels": 2,
                        "initRange": { "start": "0", "end": "720" },
                        "indexRange": { "start": "721", "end": "1480" },
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=141"
                    }
                ]
            }
        });
        let netscape = "\
.youtube.com\tTRUE\t/\tTRUE\t2147483647\tSAPISID\tsecret-sapisid
.youtube.com\tTRUE\t/\tTRUE\t2147483647\tSID\tsecret-sid
";
        let cookies = AuthCookies::from_netscape_text(netscape).expect("valid cookies");
        let transport = QueueMockTransport::new(vec![
            // Track 1: WEB_REMIX returns only 129k
            Ok(HttpResponse {
                status: 200,
                body: std_only_resp.to_string(),
            }),
            // Track 1: anonymous fallback fetches visitor_id + VISIONOS
            Ok(HttpResponse {
                status: 200,
                body: visitor_resp.to_string(),
            }),
            Ok(HttpResponse {
                status: 200,
                body: std_only_resp.to_string(),
            }),
            // Track 2: WEB_REMIX MUST still be called (not locked!) and returns itag=141
            Ok(HttpResponse {
                status: 200,
                body: premium_resp.to_string(),
            }),
        ]);
        let client = InnerTubeStreamClient::with_transport(transport, Duration::ZERO);
        client.set_auth_cookies(Some(cookies));
        client.set_page_id(Some("brand-page-123".to_string()));

        let s1 = client
            .resolve_audio_fmp4("NO_HQ_TRACK")
            .expect("track 1 falls back anonymously");
        assert_eq!(s1.client_name, "VISIONOS");
        assert_eq!(s1.itag, Some(140));
        assert!(!client.auth_stream_rejected.load(Ordering::Relaxed));

        let s2 = client
            .resolve_audio_fmp4("PREM_TRACK")
            .expect("track 2 still gets WEB_REMIX 256k");
        assert_eq!(s2.client_name, "WEB_REMIX");
        assert_eq!(s2.itag, Some(141));
        assert_eq!(s2.bitrate, 256_400);

        let urls = client
            .transport
            .captured_url
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let page_ids = client
            .transport
            .captured_page_id
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let cookies_sent = client
            .transport
            .captured_cookie
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let bodies = client
            .transport
            .captured_body
            .lock()
            .unwrap_or_else(|p| p.into_inner());

        assert_eq!(urls.len(), 4);
        assert_eq!(urls[0], YTM_PLAYER_URL);
        assert_eq!(page_ids[0].as_deref(), Some("brand-page-123"));
        assert!(bodies[0].contains("\"onBehalfOfUser\":\"brand-page-123\""));
        assert_eq!(cookies_sent[2], None); // VISIONOS stays anonymous
        assert_eq!(page_ids[2], None);
        assert_eq!(urls[3], YTM_PLAYER_URL);
        assert_eq!(page_ids[3].as_deref(), Some("brand-page-123"));
        assert!(cookies_sent[3].is_some());
    }

    #[test]
    fn genuine_auth_rejection_sets_flag_and_skips_web_remix_until_reset() {
        let visitor_resp = json!({
            "responseContext": { "visitorData": "CgtUZXN0VmlzaXRvcg%3D%3D" }
        });
        let logged_out_resp = json!({
            "responseContext": {
                "mainAppWebResponseContext": { "loggedOut": true }
            },
            "playabilityStatus": { "status": "OK" }
        });
        let free_player_resp = json!({
            "playabilityStatus": { "status": "OK" },
            "videoDetails": { "lengthSeconds": "200" },
            "streamingData": {
                "adaptiveFormats": [
                    {
                        "itag": 140,
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "bitrate": 129800,
                        "audioSampleRate": "44100",
                        "audioChannels": 2,
                        "initRange": { "start": "0", "end": "720" },
                        "indexRange": { "start": "721", "end": "1480" },
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=140"
                    }
                ]
            }
        });
        let netscape = "\
.youtube.com\tTRUE\t/\tTRUE\t2147483647\tSAPISID\tsecret-sapisid
.youtube.com\tTRUE\t/\tTRUE\t2147483647\tSID\tsecret-sid
";
        let cookies = AuthCookies::from_netscape_text(netscape).expect("valid cookies");
        let transport = QueueMockTransport::new(vec![
            // Track 1: WEB_REMIX reports loggedOut=true -> genuine auth rejection
            Ok(HttpResponse {
                status: 200,
                body: logged_out_resp.to_string(),
            }),
            // Track 1: anonymous fallback
            Ok(HttpResponse {
                status: 200,
                body: visitor_resp.to_string(),
            }),
            Ok(HttpResponse {
                status: 200,
                body: free_player_resp.to_string(),
            }),
            // Track 2: skips WEB_REMIX immediately
            Ok(HttpResponse {
                status: 200,
                body: free_player_resp.to_string(),
            }),
        ]);
        let client = InnerTubeStreamClient::with_transport(transport, Duration::ZERO);
        client.set_auth_cookies(Some(cookies));

        let s1 = client
            .resolve_audio_fmp4("TRACK1")
            .expect("should fall back to anonymous 128k stream");
        assert_eq!(s1.itag, Some(140));
        assert!(client.auth_stream_rejected.load(Ordering::Relaxed));

        let s2 = client
            .resolve_audio_fmp4("TRACK2")
            .expect("second track should resolve anonymously");
        assert_eq!(s2.itag, Some(140));

        let sent_cookies = client
            .transport
            .captured_cookie
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let sent_auth = client
            .transport
            .captured_auth
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        assert_eq!(sent_cookies.len(), 4);
        assert!(sent_cookies[0].is_some()); // WEB_REMIX probe for TRACK1
        assert!(sent_auth[0].is_some());
        assert_eq!(sent_cookies[1], None); // visitor_id
        assert_eq!(sent_cookies[2], None); // anonymous retry for TRACK1
        assert_eq!(sent_cookies[3], None); // anonymous TRACK2
        assert_eq!(sent_auth[3], None);

        // Switching page_id resets auth_stream_rejected.
        client.set_page_id(Some("new-brand-page".to_string()));
        assert!(!client.auth_stream_rejected.load(Ordering::Relaxed));
    }

    #[test]
    fn web_remix_deciphers_signature_cipher_and_n_via_quickjs() {
        let dir = std::env::current_dir()
            .expect("cwd")
            .join("target")
            .join(format!("test-tmp-stream-qjs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let embed_html = r#"<script>var cfg={"jsUrl":"\/s\/player\/mock1234\/player_ias.vflset\/en_US\/base.js","STS":20512};</script>"#;
        let web_remix_resp = json!({
            "playabilityStatus": { "status": "OK" },
            "videoDetails": { "lengthSeconds": "210" },
            "streamingData": {
                "adaptiveFormats": [
                    {
                        "itag": 141,
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "bitrate": 256400,
                        "audioSampleRate": "44100",
                        "audioChannels": 2,
                        "initRange": { "start": "0", "end": "720" },
                        "indexRange": { "start": "721", "end": "1480" },
                        "signatureCipher": "s=abc123&sp=sig&url=https%3A%2F%2Frr1.googlevideo.com%2Fvideoplayback%3Fitag%3D141%26n%3DOLDN"
                    }
                ]
            }
        });
        let netscape = "\
.youtube.com\tTRUE\t/\tTRUE\t2147483647\tSAPISID\tsecret-sapisid
.youtube.com\tTRUE\t/\tTRUE\t2147483647\tSID\tsecret-sid
";
        let cookies = AuthCookies::from_netscape_text(netscape).expect("valid cookies");
        let transport = QueueMockTransport::with_bytes(
            vec![Ok(HttpResponse {
                status: 200,
                body: web_remix_resp.to_string(),
            })],
            vec![Ok(HttpBytesResponse {
                status: 200,
                bytes: embed_html.as_bytes().to_vec(),
            })],
        );
        let client = InnerTubeStreamClient::with_transport(transport, Duration::ZERO);
        client.set_js_cache_dir(Some(dir.clone()));
        client
            .js_solver
            .precompile_module_for_test(
                "mock1234",
                20512,
                r#"
                _result.sig = (s) => s.split("").reverse().join("");
                _result.n = (n) => "UNSCRAMBLED_" + n;
                "#,
            )
            .expect("precompile mock quickjs bytecode");
        client.set_auth_cookies(Some(cookies));

        let stream = client
            .resolve_audio_fmp4("CIPHER256")
            .expect("resolve deciphered itag=141");
        assert_eq!(stream.client_name, "WEB_REMIX");
        assert_eq!(stream.itag, Some(141));
        assert_eq!(stream.bitrate, 256_400);
        assert!(stream.url.contains("sig=321cba"));
        assert!(stream.url.contains("n=UNSCRAMBLED_OLDN"));
        assert!(!stream.url.contains("n=OLDN"));

        let bodies = client
            .transport
            .captured_body
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        assert_eq!(bodies.len(), 1);
        assert!(bodies[0].contains("\"signatureTimestamp\":20512"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn throttled_visionos_video_is_skipped_and_excluding_rotates_profiles() {
        let visitor_resp = json!({
            "responseContext": { "visitorData": "CgtUZXN0VmlzaXRvcg%3D%3D" }
        });
        let player_resp = json!({
            "playabilityStatus": { "status": "OK" },
            "videoDetails": { "lengthSeconds": "240" },
            "streamingData": {
                "adaptiveFormats": [
                    {
                        "itag": 137,
                        "mimeType": "video/mp4; codecs=\"avc1.640028\"",
                        "width": 1920,
                        "height": 1080,
                        "fps": 30,
                        "bitrate": 2800000,
                        "initRange": { "start": "0", "end": "740" },
                        "indexRange": { "start": "741", "end": "1950" },
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=137"
                    }
                ]
            }
        });
        let ok = |body: &Value| {
            Ok(HttpResponse {
                status: 200,
                body: body.to_string(),
            })
        };
        let transport = QueueMockTransport::new(vec![
            ok(&visitor_resp),
            ok(&player_resp),
            ok(&player_resp),
            ok(&player_resp),
        ]);
        let client = InnerTubeStreamClient::with_transport(transport, Duration::ZERO);
        let first = client
            .resolve_video_fmp4("VTHROTTLE1", 1080)
            .expect("VISIONOS resolves first");
        assert_eq!(first.client_name, "VISIONOS");
        assert!(!client.is_visionos_video_throttled());

        client.mark_visionos_video_throttled();
        assert!(client.is_visionos_video_throttled());
        let next = client
            .resolve_video_fmp4("VTHROTTLE1", 1080)
            .expect("another profile resolves once VISIONOS is throttled");
        assert_ne!(next.client_name, "VISIONOS");

        let excl = client
            .resolve_video_fmp4_excluding("VTHROTTLE1", 1080, &["VISIONOS", next.client_name])
            .expect("excluding two video profiles still resolves");
        assert_ne!(excl.client_name, "VISIONOS");
        assert_ne!(excl.client_name, next.client_name);
    }
}
