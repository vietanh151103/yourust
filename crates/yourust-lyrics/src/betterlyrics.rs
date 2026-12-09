//! Better Lyrics (`https://lyrics-api.boidu.dev`) word-synced TTML/LRC lyrics provider.

use crate::http::LyricsHttpClient;
use crate::lrc::{parse_lrc, parse_plain_lyrics};
use crate::matching::{normalize_artist, normalize_title};
use crate::model::{LyricsDocument, LyricsError, LyricsProvider, TrackQuery};
use crate::ttml::parse_ttml;
use crate::util::{percent_encode, RateGate};
use log::{debug, warn};
use serde_json::Value;
use std::time::Duration;

const BETTER_LYRICS_BASE_URL: &str = "https://lyrics-api.boidu.dev/getLyrics";
const USER_AGENT: &str = "YouRust/0.1 (open-source desktop-music-client)";

pub(crate) fn build_get_lyrics_url(
    base_url: &str,
    song: &str,
    artist: &str,
    query: &TrackQuery,
) -> Option<String> {
    let clean_song = song.trim();
    if clean_song.is_empty() {
        return None;
    }
    let clean_artist = artist.trim();
    let mut url = format!("{base_url}?s={}", percent_encode(clean_song));
    if !clean_artist.is_empty() {
        url.push_str("&a=");
        url.push_str(&percent_encode(clean_artist));
    }
    if let Some(ref album) = query.album {
        let clean_album = album.trim();
        if !clean_album.is_empty() {
            url.push_str("&al=");
            url.push_str(&percent_encode(clean_album));
        }
    }
    if let Some(dur) = query.duration_secs.filter(|d| *d > 0) {
        url.push_str(&format!("&d={dur}"));
    }
    Some(url)
}

pub(crate) fn fetch_text_with_gate<C: LyricsHttpClient>(
    client: &C,
    gate: &RateGate,
    url: &str,
) -> Result<(u16, String), LyricsError> {
    gate.acquire();
    let (status, body) = client.get_text(
        url,
        &[
            (
                "Accept",
                "application/json, application/ttml+xml, text/plain",
            ),
            ("User-Agent", USER_AGENT),
        ],
    )?;
    if status == 429 {
        return Err(LyricsError::RateLimited);
    }
    Ok((status, body))
}

pub(crate) fn decode_lyrics_payload(
    raw_lyrics: &str,
    format_hint: Option<&str>,
    provider_name: &str,
    matched_title: Option<String>,
    matched_artist: Option<String>,
    attribution: &str,
) -> Result<Option<LyricsDocument>, LyricsError> {
    let trimmed = raw_lyrics.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let fmt_lower = format_hint.unwrap_or("").trim().to_ascii_lowercase();

    let mut doc = if fmt_lower == "ttml" || trimmed.starts_with('<') {
        parse_ttml(trimmed, provider_name)?
    } else if fmt_lower == "lrc" || trimmed.contains('[') && trimmed.contains(':') {
        let parsed = parse_lrc(trimmed, provider_name)?;
        if parsed.lines.is_empty() {
            match parse_plain_lyrics(trimmed, provider_name) {
                Some(plain) => plain,
                None => return Ok(None),
            }
        } else {
            parsed
        }
    } else {
        match parse_plain_lyrics(trimmed, provider_name) {
            Some(plain) => plain,
            None => return Ok(None),
        }
    };

    if doc.lines.is_empty() {
        return Ok(None);
    }
    doc.matched_title = matched_title;
    doc.matched_artist = matched_artist;
    doc.attribution = Some(attribution.to_string());
    Ok(Some(doc))
}

fn non_empty_str(val: Option<&Value>) -> Option<String> {
    val.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

fn parse_rest_lyrics_response(
    body: &str,
    provider_name: &str,
    attribution: &str,
) -> Result<Option<LyricsDocument>, LyricsError> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.starts_with('<') {
        return decode_lyrics_payload(
            trimmed,
            Some("ttml"),
            provider_name,
            None,
            None,
            attribution,
        );
    }

    let root: Value = match serde_json::from_str(trimmed) {
        Ok(v) => v,
        Err(err) => {
            warn!("failed to decode {provider_name} JSON response: {err}");
            return Ok(None);
        }
    };

    if root.get("success").and_then(Value::as_bool) == Some(false) {
        return Ok(None);
    }

    let container = root.get("data").filter(|d| d.is_object()).unwrap_or(&root);

    let matched_title = non_empty_str(container.get("song").or_else(|| container.get("title")));
    let matched_artist = non_empty_str(container.get("artist"));
    let format_hint = non_empty_str(container.get("format"));

    let raw_payload = non_empty_str(
        container
            .get("ttml")
            .or_else(|| container.get("lyrics"))
            .or_else(|| container.get("syncedLyrics"))
            .or_else(|| container.get("plainLyrics")),
    );

    if let Some(payload) = raw_payload {
        let format_override = if container.get("ttml").and_then(Value::as_str).is_some() {
            Some("ttml")
        } else {
            format_hint.as_deref()
        };
        return decode_lyrics_payload(
            &payload,
            format_override,
            provider_name,
            matched_title,
            matched_artist,
            attribution,
        );
    }

    Ok(None)
}

/// Official Better Lyrics provider querying `https://lyrics-api.boidu.dev/getLyrics`.
pub struct BetterLyricsProvider<C: LyricsHttpClient> {
    client: C,
    gate: RateGate,
}

impl<C: LyricsHttpClient> BetterLyricsProvider<C> {
    /// Creates a [`BetterLyricsProvider`] with a 500 ms minimum request interval.
    pub fn new(client: C) -> Self {
        Self {
            client,
            gate: RateGate::new(Duration::from_millis(500)),
        }
    }

    /// Overrides the minimum interval between HTTP calls (useful in unit tests).
    pub fn with_min_interval(mut self, interval: Duration) -> Self {
        self.gate.set_min_interval(interval);
        self
    }

    fn query_once(
        &self,
        song: &str,
        artist: &str,
        query: &TrackQuery,
    ) -> Result<Option<LyricsDocument>, LyricsError> {
        let Some(url) = build_get_lyrics_url(BETTER_LYRICS_BASE_URL, song, artist, query) else {
            return Ok(None);
        };
        let (status, body) = fetch_text_with_gate(&self.client, &self.gate, &url)?;
        if status != 200 {
            debug!("Better Lyrics returned HTTP {status} for `{song}`");
            return Ok(None);
        }
        parse_rest_lyrics_response(&body, self.name(), "Better Lyrics")
    }
}

impl<C: LyricsHttpClient> LyricsProvider for BetterLyricsProvider<C> {
    fn name(&self) -> &'static str {
        "betterlyrics"
    }

    fn supports_word_sync(&self) -> bool {
        true
    }

    fn fetch(&self, query: &TrackQuery) -> Result<Option<LyricsDocument>, LyricsError> {
        if let Some(doc) = self.query_once(&query.title, &query.artist, query)? {
            return Ok(Some(doc));
        }
        let norm_title = normalize_title(&query.title);
        let norm_artist = normalize_artist(&query.artist);
        if (!norm_title.is_empty() && !norm_title.eq_ignore_ascii_case(query.title.trim()))
            || (!norm_artist.is_empty() && !norm_artist.eq_ignore_ascii_case(query.artist.trim()))
        {
            let retry_title = if norm_title.is_empty() {
                query.title.trim()
            } else {
                norm_title.as_str()
            };
            let retry_artist = if norm_artist.is_empty() {
                query.artist.trim()
            } else {
                norm_artist.as_str()
            };
            return self.query_once(retry_title, retry_artist, query);
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::LyricFormat;
    use serde_json::json;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    struct QueueMockHttp {
        responses: Mutex<VecDeque<Result<(u16, String), LyricsError>>>,
        requested_urls: Mutex<Vec<String>>,
    }

    impl QueueMockHttp {
        fn new(responses: Vec<Result<(u16, String), LyricsError>>) -> Self {
            Self {
                responses: Mutex::new(VecDeque::from(responses)),
                requested_urls: Mutex::new(Vec::new()),
            }
        }

        fn calls(&self) -> Vec<String> {
            self.requested_urls
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone()
        }
    }

    impl LyricsHttpClient for QueueMockHttp {
        fn get_text(
            &self,
            url: &str,
            _headers: &[(&str, &str)],
        ) -> Result<(u16, String), LyricsError> {
            self.requested_urls
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(url.to_string());
            self.responses
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .pop_front()
                .unwrap_or_else(|| panic!("unexpected HTTP GET to {url}"))
        }

        fn post_text(
            &self,
            url: &str,
            _headers: &[(&str, &str)],
            _body: &str,
        ) -> Result<(u16, String), LyricsError> {
            Err(LyricsError::Http(format!("unexpected HTTP POST to {url}")))
        }
    }

    const SAMPLE_TTML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<tt xmlns="http://www.w3.org/ns/ttml" xmlns:itunes="http://music.apple.com/lyric-ttml-internal" itunes:timing="Word">
  <body><div>
    <p begin="00:05.000" end="00:08.000">
      <span begin="00:05.000" end="00:06.200">Blinding </span>
      <span begin="00:06.200" end="00:08.000">lights</span>
    </p>
  </div></body>
</tt>"#;

    #[test]
    fn fetches_word_synced_ttml_from_flat_and_wrapped_json() {
        let wrapped = json!({
            "success": true,
            "data": {
                "song": "Blinding Lights",
                "artist": "The Weeknd",
                "format": "ttml",
                "lyrics": SAMPLE_TTML
            }
        });
        let flat = json!({
            "title": "Blinding Lights",
            "artist": "The Weeknd",
            "ttml": SAMPLE_TTML
        });

        let provider = BetterLyricsProvider::new(QueueMockHttp::new(vec![
            Ok((200, wrapped.to_string())),
            Ok((200, flat.to_string())),
        ]))
        .with_min_interval(Duration::ZERO);

        let query = TrackQuery {
            title: "Blinding Lights".to_string(),
            artist: "The Weeknd".to_string(),
            album: Some("After Hours".to_string()),
            duration_secs: Some(200),
            track_id: Some("4NRXx6U8ABQ".to_string()),
        };

        let doc1 = provider
            .fetch(&query)
            .expect("wrapped json ok")
            .expect("wrapped doc present");
        assert_eq!(doc1.provider, "betterlyrics");
        assert_eq!(doc1.format, LyricFormat::WordSynced);
        assert_eq!(doc1.attribution.as_deref(), Some("Better Lyrics"));
        assert_eq!(doc1.lines[0].words.len(), 2);

        let doc2 = provider
            .fetch(&query)
            .expect("flat json ok")
            .expect("flat doc present");
        assert_eq!(doc2.format, LyricFormat::WordSynced);
        assert!(provider.client.calls()[0]
            .contains("lyrics-api.boidu.dev/getLyrics?s=Blinding%20Lights&a=The%20Weeknd"));
    }

    #[test]
    fn stops_immediately_on_http_429_rate_limit() {
        let provider = BetterLyricsProvider::new(QueueMockHttp::new(vec![Ok((
            429,
            "Too Many Requests".to_string(),
        ))]))
        .with_min_interval(Duration::ZERO);

        let err = provider
            .fetch(&TrackQuery {
                title: "Song (Official Audio)".to_string(),
                artist: "Artist".to_string(),
                album: None,
                duration_secs: None,
                track_id: None,
            })
            .expect_err("must stop immediately on 429");
        assert!(matches!(err, LyricsError::RateLimited));
        assert_eq!(provider.client.calls().len(), 1);
    }

    #[test]
    fn returns_none_on_404_or_empty_title() {
        let provider =
            BetterLyricsProvider::new(QueueMockHttp::new(vec![Ok((404, "Not Found".to_string()))]))
                .with_min_interval(Duration::ZERO);

        let empty_hit = provider
            .fetch(&TrackQuery {
                title: "   ".to_string(),
                artist: "Artist".to_string(),
                album: None,
                duration_secs: None,
                track_id: None,
            })
            .expect("empty title ok");
        assert!(empty_hit.is_none());
        assert!(provider.client.calls().is_empty());

        let miss = provider
            .fetch(&TrackQuery {
                title: "Unknown Track".to_string(),
                artist: "Artist".to_string(),
                album: None,
                duration_secs: None,
                track_id: None,
            })
            .expect("404 ok");
        assert!(miss.is_none());
    }
}
