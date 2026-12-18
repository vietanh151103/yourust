//! Fast direct InnerTube `/youtubei/v1/player` stream backend chained with `YtDlpBackend` fallback.

use log::debug;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use yourust_player::{
    extract_stream_itag, extract_youtube_video_id, parse_stream_ttl, stream_activation_delay,
    ChainedResolveBackend, MediaMode, PlayerConfig, ResolveBackend, ResolvedStream, YtDlpBackend,
};
use yourust_source::{InnerTubeStreamClient, SourceError, StreamMediaKind, WinHttpTransport};

const TTL_SAFETY_MARGIN_SECS: u64 = 300;
const MIN_STREAM_TTL_SECS: u64 = 60;
const MAX_STREAM_TTL_SECS: u64 = 7200;

/// Primary [`ResolveBackend`] calling YouTube InnerTube `/youtubei/v1/player` directly via WinHTTP.
pub struct InnerTubeResolveBackend {
    client: InnerTubeStreamClient<WinHttpTransport>,
}

impl Default for InnerTubeResolveBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl InnerTubeResolveBackend {
    /// Creates a new WinHTTP-backed direct InnerTube stream resolver.
    pub fn new() -> Self {
        Self {
            client: InnerTubeStreamClient::new(),
        }
    }
}

impl ResolveBackend for InnerTubeResolveBackend {
    fn resolve_batch(
        &self,
        urls: &[String],
        mode: MediaMode,
        _prefer_hls: bool,
        _cookie_file: Option<&Path>,
        on_resolved: &mut dyn FnMut(String, ResolvedStream),
    ) -> Result<(), String> {
        let kind = match mode {
            MediaMode::Audio => StreamMediaKind::Audio,
            MediaMode::Video => StreamMediaKind::Video,
        };

        for url in urls {
            let Some(video_id) = extract_youtube_video_id(url) else {
                continue;
            };
            match self.client.resolve_stream(&video_id, kind) {
                Ok(direct) => {
                    let now_unix = current_unix_secs();
                    let ttl = compute_direct_stream_ttl(
                        &direct.stream_url,
                        direct.audio_url.as_deref(),
                        direct.expires_in_secs,
                        now_unix,
                    );
                    let now = Instant::now();
                    let ready_at =
                        stream_activation_delay(&direct.stream_url, direct.audio_url.as_deref())
                            .map(|d| now + d);
                    let itag = direct.itag.or_else(|| {
                        extract_stream_itag(
                            direct.audio_url.as_deref().unwrap_or(&direct.stream_url),
                        )
                    });
                    let resolved = ResolvedStream {
                        stream_url: direct.stream_url,
                        audio_url: direct.audio_url,
                        user_agent: Some(direct.user_agent),
                        duration_secs: direct.duration_secs,
                        expires_at: now + ttl,
                        ready_at,
                        source: Some(format!("innertube:{}", direct.client_name)),
                        itag,
                    };
                    on_resolved(video_id, resolved);
                }
                Err(SourceError::RateLimited) => {
                    return Err("InnerTube rate limited (HTTP 429)".to_string());
                }
                Err(SourceError::BlockedByChallenge(msg)) => {
                    return Err(format!("InnerTube verification challenge detected: {msg}"));
                }
                Err(err) => {
                    debug!("InnerTube stream resolve missed {video_id} ({kind:?}): {err}");
                }
            }
        }

        Ok(())
    }
}

/// Builds the production fast resolver: direct InnerTube `/player` first, `yt-dlp` fallback second.
pub fn build_fast_resolve_backend(config: &PlayerConfig) -> Arc<dyn ResolveBackend> {
    let primary: Arc<dyn ResolveBackend> = Arc::new(InnerTubeResolveBackend::new());
    let fallback: Arc<dyn ResolveBackend> = Arc::new(YtDlpBackend::new(
        config.yt_dlp_path.clone(),
        config.js_runtime.clone(),
        config.cache_dir.clone(),
    ));
    Arc::new(ChainedResolveBackend::new(primary, fallback))
}

/// Computes a conservative cache TTL from URL `expire=` timestamps and InnerTube `expiresInSeconds`.
pub fn compute_direct_stream_ttl(
    stream_url: &str,
    audio_url: Option<&str>,
    expires_in_secs: Option<u64>,
    now_unix_secs: u64,
) -> Duration {
    let mut ttl = parse_stream_ttl(stream_url, now_unix_secs);
    if let Some(audio) = audio_url {
        ttl = ttl.min(parse_stream_ttl(audio, now_unix_secs));
    }
    if let Some(exp_in) = expires_in_secs {
        let clamped = exp_in
            .saturating_sub(TTL_SAFETY_MARGIN_SECS)
            .clamp(MIN_STREAM_TTL_SECS, MAX_STREAM_TTL_SECS);
        ttl = ttl.min(Duration::from_secs(clamped));
    }
    ttl
}

fn current_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_direct_stream_ttl_respects_url_expire_and_expires_in_margin() {
        let now = 1_700_000_000;

        // URL expires in 3600s (-> 3300s safe), expiresInSeconds is 21600s (-> capped 7200s).
        let ttl_url_bound = compute_direct_stream_ttl(
            "https://rr1.googlevideo.com/videoplayback?expire=1700003600",
            Some("https://rr1.googlevideo.com/videoplayback?expire=1700005000"),
            Some(21600),
            now,
        );
        assert_eq!(ttl_url_bound, Duration::from_secs(3300));

        // Audio expires sooner (1800s -> 1500s safe).
        let ttl_audio_bound = compute_direct_stream_ttl(
            "https://rr1.googlevideo.com/videoplayback?expire=1700003600",
            Some("https://rr1.googlevideo.com/videoplayback?expire=1700001800"),
            Some(21600),
            now,
        );
        assert_eq!(ttl_audio_bound, Duration::from_secs(1500));

        // expiresInSeconds is tighter (900s -> 600s safe).
        let ttl_exp_in_bound = compute_direct_stream_ttl(
            "https://rr1.googlevideo.com/videoplayback?expire=1700003600",
            None,
            Some(900),
            now,
        );
        assert_eq!(ttl_exp_in_bound, Duration::from_secs(600));
    }
}
