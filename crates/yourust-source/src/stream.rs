//! Direct YouTube InnerTube `/youtubei/v1/player` stream URL extraction without spawning `yt-dlp`.

use crate::http::HttpTransport;
use crate::rate_limit::RateLimiter;
use crate::SourceError;
use log::debug;
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const YT_PLAYER_URL: &str = "https://www.youtube.com/youtubei/v1/player?prettyPrint=false";
const YT_VISITOR_ID_URL: &str = "https://www.youtube.com/youtubei/v1/visitor_id?prettyPrint=false";
const YT_ORIGIN: &str = "https://www.youtube.com";
const DEFAULT_STREAM_MIN_INTERVAL: Duration = Duration::from_millis(100);
const RATE_LIMIT_COOLDOWN: Duration = Duration::from_secs(300);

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

/// Direct InnerTube `/youtubei/v1/player` client using a pluggable [`HttpTransport`].
pub struct InnerTubeStreamClient<T: HttpTransport> {
    transport: T,
    limiter: RateLimiter,
    rate_limited_until: Mutex<Option<Instant>>,
    visitor_data: Mutex<Option<String>>,
}

#[cfg(windows)]
impl Default for InnerTubeStreamClient<crate::http::WinHttpTransport> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(windows)]
impl InnerTubeStreamClient<crate::http::WinHttpTransport> {
    /// Creates a production stream client backed by Windows WinHTTP.
    pub fn new() -> Self {
        Self::with_transport(
            crate::http::WinHttpTransport::new(),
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
        }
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
        let trimmed = video_id.trim();
        if trimmed.is_empty() {
            return Err(SourceError::InvalidInput(
                "video id cannot be empty".to_string(),
            ));
        }
        if self.is_rate_limited() {
            return Err(SourceError::RateLimited);
        }

        let mut last_err: Option<SourceError> = None;
        let mut cached_visitor_data: Option<Option<String>> = None;

        for profile in CLIENT_PROFILES {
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

            match parse_innertube_player_response(
                trimmed,
                &root,
                kind,
                profile.client_name,
                profile.user_agent,
                profile.prefer_hls_manifest,
            ) {
                Ok(mut stream) => {
                    if stream.is_hls {
                        let headers = [("User-Agent", stream.user_agent.as_str())];
                        match self.transport.get_bytes(&stream.stream_url, &headers) {
                            Ok(resp) if (200..300).contains(&resp.status) => {
                                if let Ok(m3u8_text) = std::str::from_utf8(&resp.bytes) {
                                    if let Some((selected_url, selected_audio)) =
                                        select_hls_media_variant(m3u8_text, kind)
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
                            debug!(
                                "InnerTube {} HLS stream for {trimmed} carries epbp=1 (broken 404); deferring to fallback",
                                profile.client_name
                            );
                            return Err(SourceError::Parse(
                                "InnerTube HLS stream carries epbp=1; deferring to fallback"
                                    .to_string(),
                            ));
                        }
                    }
                    return Ok(stream);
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

    let best_audio = select_best_audio(&adaptive);
    let best_video = select_best_video(&adaptive);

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
            if let Some(m) = select_best_muxed(&muxed) {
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
            if let Some(m) = select_best_muxed(&muxed) {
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
                approx_duration_ms,
                is_default_audio,
            })
        })
        .collect()
}

fn select_best_audio(formats: &[FormatCandidate]) -> Option<&FormatCandidate> {
    formats
        .iter()
        .filter(|f| f.mime_type.starts_with("audio/"))
        .max_by_key(|f| {
            let effective_score = if f.mime_type.contains("opus") {
                f.bitrate.saturating_mul(115) / 100
            } else if f.mime_type.contains("mp4a") {
                f.bitrate
            } else {
                f.bitrate.saturating_mul(90) / 100
            };
            (f.is_default_audio, effective_score, f.bitrate)
        })
}

fn select_best_video(formats: &[FormatCandidate]) -> Option<&FormatCandidate> {
    formats
        .iter()
        .filter(|f| f.mime_type.starts_with("video/"))
        .max_by_key(|f| {
            let within_cap = f.height > 0 && f.height <= 1080;
            let non_av1 = !f.mime_type.contains("av01");
            (within_cap, non_av1, f.height, f.bitrate)
        })
}

fn select_best_muxed(formats: &[FormatCandidate]) -> Option<&FormatCandidate> {
    formats.iter().max_by_key(|f| {
        let within_cap = f.height <= 1080;
        let non_av1 = !f.mime_type.contains("av01");
        (within_cap, non_av1, f.height, f.bitrate)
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
                let within_cap = v.height > 0 && v.height <= 1080;
                (within_cap, v.non_av1, v.height, v.bandwidth)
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
    }

    impl QueueMockTransport {
        fn new(responses: Vec<Result<HttpResponse, SourceError>>) -> Self {
            Self {
                responses: Mutex::new(VecDeque::from(responses)),
                bytes_responses: Mutex::new(VecDeque::new()),
                captured_ua: Mutex::new(Vec::new()),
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
            }
        }
    }

    impl HttpTransport for QueueMockTransport {
        fn post_json(
            &self,
            _url: &str,
            headers: &[(&str, &str)],
            _body: &str,
        ) -> Result<HttpResponse, SourceError> {
            let ua = headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("user-agent"))
                .map(|(_, v)| (*v).to_string());
            self.captured_ua
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(ua);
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
            Some("https://manifest.googlevideo.com/api/manifest/hls_playlist/itag/234/playlist/index.m3u8")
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
}
