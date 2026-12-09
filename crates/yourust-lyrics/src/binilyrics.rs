//! BiniLyrics / lrc.red (`https://lyrics-api.binimum.org`) word-synced TTML lyrics provider.

use crate::betterlyrics::{decode_lyrics_payload, fetch_text_with_gate};
use crate::http::LyricsHttpClient;
use crate::matching::{normalize_title, score_candidate, string_similarity, MatchCandidate};
use crate::model::{LyricsDocument, LyricsError, LyricsProvider, TrackQuery};
use crate::util::{percent_encode, RateGate};
use log::{debug, warn};
use serde::Deserialize;
use std::time::Duration;

const BINILYRICS_BASE_URL: &str = "https://lyrics-api.binimum.org/";

#[derive(Debug, Deserialize)]
struct BiniSearchResponse {
    #[serde(default)]
    results: Vec<BiniCandidate>,
}

#[derive(Debug, Deserialize)]
struct BiniCandidate {
    #[serde(default)]
    track_name: Option<String>,
    #[serde(default)]
    artist_name: Option<String>,
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    timing_type: Option<String>,
    #[serde(default, rename = "lyricsUrl", alias = "ttmlUrl", alias = "url")]
    lyrics_url: Option<String>,
}

fn build_binilyrics_search_url(query: &TrackQuery) -> Option<String> {
    let clean_title = query.title.trim();
    if clean_title.is_empty() {
        return None;
    }
    let mut url = format!(
        "{BINILYRICS_BASE_URL}?title={}",
        percent_encode(clean_title)
    );
    let clean_artist = query.artist.trim();
    if !clean_artist.is_empty() {
        url.push_str("&artist=");
        url.push_str(&percent_encode(clean_artist));
    }
    if let Some(ref album) = query.album {
        let clean_album = album.trim();
        if !clean_album.is_empty() {
            url.push_str("&album=");
            url.push_str(&percent_encode(clean_album));
        }
    }
    if let Some(dur) = query.duration_secs.filter(|d| *d > 0) {
        url.push_str(&format!("&duration={dur}"));
    }
    Some(url)
}

/// BiniLyrics / `lrc.red` search & TTML provider (`https://lyrics-api.binimum.org/?title=...&artist=...`).
pub struct BiniLyricsProvider<C: LyricsHttpClient> {
    client: C,
    gate: RateGate,
}

impl<C: LyricsHttpClient> BiniLyricsProvider<C> {
    /// Creates a [`BiniLyricsProvider`] with a 500 ms minimum request interval.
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

    fn pick_best_candidate<'a>(
        query: &TrackQuery,
        candidates: &'a [BiniCandidate],
    ) -> Option<&'a BiniCandidate> {
        let mut best_accepted: Option<(f64, &'a BiniCandidate)> = None;
        let mut loose_fallback: Option<(f64, &'a BiniCandidate)> = None;
        let q_title_norm = normalize_title(&query.title);

        for cand in candidates {
            let Some(ref url) = cand
                .lyrics_url
                .as_deref()
                .map(str::trim)
                .filter(|u| u.starts_with("https://"))
            else {
                continue;
            };
            let _ = url;
            let title = cand.track_name.as_deref().unwrap_or("");
            let artist = cand.artist_name.as_deref().unwrap_or("");
            let duration_secs = cand
                .duration
                .filter(|d| d.is_finite() && *d > 0.0)
                .map(|d| d.round().clamp(0.0, f64::from(u32::MAX)) as u32);
            let is_word = cand
                .timing_type
                .as_deref()
                .is_some_and(|t| t.eq_ignore_ascii_case("word"));
            let has_synced = is_word
                || cand
                    .timing_type
                    .as_deref()
                    .is_some_and(|t| t.eq_ignore_ascii_case("line"));
            let word_bonus = if is_word { 0.08 } else { 0.0 };

            let score = score_candidate(
                query,
                &MatchCandidate {
                    title,
                    artist,
                    duration_secs,
                    has_synced,
                },
            );
            let total = score.total + word_bonus;

            if score.accepted {
                if best_accepted.as_ref().is_none_or(|(s, _)| total > *s) {
                    best_accepted = Some((total, cand));
                }
            } else {
                let title_sim = string_similarity(&q_title_norm, &normalize_title(title));
                if title_sim >= 0.80 && loose_fallback.as_ref().is_none_or(|(s, _)| total > *s) {
                    loose_fallback = Some((total, cand));
                }
            }
        }

        best_accepted
            .map(|(_, c)| c)
            .or_else(|| loose_fallback.map(|(_, c)| c))
    }
}

impl<C: LyricsHttpClient> LyricsProvider for BiniLyricsProvider<C> {
    fn name(&self) -> &'static str {
        "binilyrics"
    }

    fn supports_word_sync(&self) -> bool {
        true
    }

    fn fetch(&self, query: &TrackQuery) -> Result<Option<LyricsDocument>, LyricsError> {
        let Some(url) = build_binilyrics_search_url(query) else {
            return Ok(None);
        };
        let (status, body) = fetch_text_with_gate(&self.client, &self.gate, &url)?;
        if status != 200 {
            debug!("BiniLyrics returned HTTP {status} for `{}`", query.title);
            return Ok(None);
        }

        let parsed: BiniSearchResponse = match serde_json::from_str(&body) {
            Ok(v) => v,
            Err(err) => {
                warn!("failed to decode BiniLyrics search JSON: {err}");
                return Ok(None);
            }
        };

        let Some(best) = Self::pick_best_candidate(query, &parsed.results) else {
            return Ok(None);
        };
        let Some(lyrics_url) = best
            .lyrics_url
            .as_deref()
            .map(str::trim)
            .filter(|u| u.starts_with("https://"))
        else {
            return Ok(None);
        };

        let (dl_status, dl_body) = fetch_text_with_gate(&self.client, &self.gate, lyrics_url)?;
        if dl_status != 200 {
            debug!("BiniLyrics file download returned HTTP {dl_status} for `{lyrics_url}`");
            return Ok(None);
        }

        let format_hint = if lyrics_url.to_ascii_lowercase().ends_with(".ttml") {
            Some("ttml")
        } else if lyrics_url.to_ascii_lowercase().ends_with(".lrc") {
            Some("lrc")
        } else {
            None
        };

        decode_lyrics_payload(
            &dl_body,
            format_hint,
            self.name(),
            best.track_name.clone(),
            best.artist_name.clone(),
            "BiniLyrics",
        )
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
    <p begin="00:27.395" end="00:30.189">
      <span begin="00:27.395" end="00:28.500">I been </span>
      <span begin="00:28.500" end="00:30.189">tryna call</span>
    </p>
  </div></body>
</tt>"#;

    #[test]
    fn selects_best_candidate_from_results_and_fetches_ttml_from_lrc_red() {
        let search_json = json!({
            "results": [
                {
                    "album_name": "Blinding Lights (Remix) - Single",
                    "artist_name": "The Weeknd, ROSALÍA",
                    "duration": 216,
                    "isrc": "USUG12004507",
                    "lyricsUrl": "https://lrc.red/s/USUG12004507.ttml",
                    "timing_type": "word",
                    "track_name": "Blinding Lights (Remix)"
                },
                {
                    "album_name": "After Hours",
                    "artist_name": "The Weeknd",
                    "duration": 200,
                    "isrc": "USUG11904206",
                    "lyricsUrl": "https://lrc.red/s/USUG11904206.ttml",
                    "timing_type": "word",
                    "track_name": "Blinding Lights"
                }
            ]
        });

        let provider = BiniLyricsProvider::new(QueueMockHttp::new(vec![
            Ok((200, search_json.to_string())),
            Ok((200, SAMPLE_TTML.to_string())),
        ]))
        .with_min_interval(Duration::ZERO);

        let query = TrackQuery {
            title: "Blinding Lights".to_string(),
            artist: "The Weeknd".to_string(),
            album: Some("After Hours".to_string()),
            duration_secs: Some(200),
            track_id: Some("J7p4bzqLvCw".to_string()),
        };

        let doc = provider
            .fetch(&query)
            .expect("binilyrics ok")
            .expect("candidate matched");
        assert_eq!(doc.provider, "binilyrics");
        assert_eq!(doc.format, LyricFormat::WordSynced);
        assert_eq!(doc.attribution.as_deref(), Some("BiniLyrics"));
        assert_eq!(doc.matched_title.as_deref(), Some("Blinding Lights"));
        assert_eq!(doc.matched_artist.as_deref(), Some("The Weeknd"));
        assert_eq!(doc.lines[0].words.len(), 2);

        let calls = provider.client.calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(
            calls[0],
            "https://lyrics-api.binimum.org/?title=Blinding%20Lights&artist=The%20Weeknd&album=After%20Hours&duration=200"
        );
        assert_eq!(calls[1], "https://lrc.red/s/USUG11904206.ttml");
    }

    #[test]
    fn stops_immediately_on_http_429_rate_limit() {
        let provider = BiniLyricsProvider::new(QueueMockHttp::new(vec![Ok((
            429,
            "Rate Limited".to_string(),
        ))]))
        .with_min_interval(Duration::ZERO);

        let err = provider
            .fetch(&TrackQuery {
                title: "Song".to_string(),
                artist: "Artist".to_string(),
                album: None,
                duration_secs: None,
                track_id: None,
            })
            .expect_err("must stop on 429");
        assert!(matches!(err, LyricsError::RateLimited));
    }

    #[test]
    fn returns_none_on_404_or_empty_results() {
        let provider = BiniLyricsProvider::new(QueueMockHttp::new(vec![
            Ok((404, String::new())),
            Ok((200, json!({ "results": [] }).to_string())),
        ]))
        .with_min_interval(Duration::ZERO);

        let query = TrackQuery {
            title: "Song".to_string(),
            artist: "Artist".to_string(),
            album: None,
            duration_secs: None,
            track_id: None,
        };
        assert!(provider.fetch(&query).expect("404 ok").is_none());
        assert!(provider.fetch(&query).expect("empty results ok").is_none());
    }
}
