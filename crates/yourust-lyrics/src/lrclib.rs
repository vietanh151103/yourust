//! LRCLIB (`https://lrclib.net/api`) synchronized and plain lyrics provider.

use crate::http::LyricsHttpClient;
use crate::lrc::{parse_lrc, parse_plain_lyrics};
use crate::matching::{normalize_artist, normalize_title, score_candidate, MatchCandidate};
use crate::model::{LyricsDocument, LyricsError, LyricsProvider, TrackQuery};
use crate::util::{percent_encode, RateGate};
use log::{debug, warn};
use serde::Deserialize;
use std::time::Duration;

const LRCLIB_BASE_URL: &str = "https://lrclib.net/api";
const MAX_DURATION_TOLERANCE_SECS: u32 = 6;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LrclibRecord {
    #[serde(default)]
    track_name: String,
    #[serde(default)]
    artist_name: String,
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    instrumental: Option<bool>,
    #[serde(default)]
    plain_lyrics: Option<String>,
    #[serde(default)]
    synced_lyrics: Option<String>,
}

impl LrclibRecord {
    fn duration_secs_rounded(&self) -> Option<u32> {
        self.duration
            .filter(|d| d.is_finite() && *d >= 0.0)
            .map(|d| d.round() as u32)
    }

    fn has_synced(&self) -> bool {
        self.synced_lyrics
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
    }

    fn has_plain(&self) -> bool {
        self.plain_lyrics
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
    }
}

/// Lyrics provider querying the public LRCLIB REST API with local rate limiting.
pub struct LrclibProvider<C: LyricsHttpClient> {
    client: C,
    gate: RateGate,
}

impl<C: LyricsHttpClient> LrclibProvider<C> {
    /// Creates an [`LrclibProvider`] using `client` with a 500 ms minimum request interval.
    pub fn new(client: C) -> Self {
        Self {
            client,
            gate: RateGate::new(Duration::from_millis(500)),
        }
    }

    /// Overrides the minimum interval between HTTP calls (useful for deterministic unit tests).
    pub fn with_min_interval(mut self, interval: Duration) -> Self {
        self.gate.set_min_interval(interval);
        self
    }

    fn get_json(&self, url: &str) -> Result<(u16, String), LyricsError> {
        self.gate.acquire();
        let (status, body) = self.client.get_text(
            url,
            &[
                ("Accept", "application/json"),
                ("User-Agent", "YouRust/0.1 (desktop-music-client)"),
            ],
        )?;
        if status == 429 {
            return Err(LyricsError::RateLimited);
        }
        Ok((status, body))
    }
}

impl<C: LyricsHttpClient> LyricsProvider for LrclibProvider<C> {
    fn name(&self) -> &'static str {
        "lrclib"
    }

    fn fetch(&self, query: &TrackQuery) -> Result<Option<LyricsDocument>, LyricsError> {
        let norm_title = normalize_title(&query.title);
        let norm_artist = normalize_artist(&query.artist);
        if norm_title.is_empty() || norm_artist.is_empty() {
            return Ok(None);
        }

        let mut get_url = format!(
            "{LRCLIB_BASE_URL}/get?track_name={}&artist_name={}",
            percent_encode(&norm_title),
            percent_encode(&norm_artist)
        );
        if let Some(ref alb) = query.album {
            let clean_alb = alb.trim();
            if !clean_alb.is_empty() {
                get_url.push_str("&album_name=");
                get_url.push_str(&percent_encode(clean_alb));
            }
        }
        if let Some(dur) = query.duration_secs {
            get_url.push_str(&format!("&duration={dur}"));
        }

        let mut plain_fallback: Option<LyricsDocument> = None;

        let (get_status, get_body) = self.get_json(&get_url)?;
        if get_status == 200 {
            if let Ok(rec) = serde_json::from_str::<LrclibRecord>(&get_body) {
                if rec.instrumental == Some(true) && !rec.has_synced() && !rec.has_plain() {
                    return Ok(None);
                }
                let dur_ok = match (query.duration_secs, rec.duration_secs_rounded()) {
                    (Some(q), Some(c)) => q.abs_diff(c) <= MAX_DURATION_TOLERANCE_SECS,
                    _ => true,
                };
                if dur_ok {
                    if let Some(doc) = record_to_document(&rec, "lrclib") {
                        if doc.format != crate::model::LyricFormat::Plain {
                            return Ok(Some(doc));
                        }
                        plain_fallback = Some(doc);
                    }
                }
            }
        } else if get_status != 404 {
            debug!("LRCLIB /api/get returned HTTP {get_status}");
        }

        let search_url = format!(
            "{LRCLIB_BASE_URL}/search?track_name={}&artist_name={}",
            percent_encode(&norm_title),
            percent_encode(&norm_artist)
        );
        let (search_status, search_body) = self.get_json(&search_url)?;
        if search_status == 200 {
            let records: Vec<LrclibRecord> = match serde_json::from_str(&search_body) {
                Ok(list) => list,
                Err(err) => {
                    warn!("LRCLIB /api/search JSON parse failed: {err}");
                    return Ok(plain_fallback);
                }
            };

            let mut best: Option<(f64, &LrclibRecord)> = None;
            for rec in &records {
                if !rec.has_synced() && !rec.has_plain() {
                    continue;
                }
                let cand = MatchCandidate {
                    title: &rec.track_name,
                    artist: &rec.artist_name,
                    duration_secs: rec.duration_secs_rounded(),
                    has_synced: rec.has_synced(),
                };
                let score = score_candidate(query, &cand);
                if score.accepted && best.is_none_or(|(best_score, _)| score.total > best_score) {
                    best = Some((score.total, rec));
                }
            }

            if let Some((_, rec)) = best {
                if let Some(doc) = record_to_document(rec, "lrclib") {
                    return Ok(Some(doc));
                }
            }
        } else if search_status != 404 {
            debug!("LRCLIB /api/search returned HTTP {search_status}");
        }

        Ok(plain_fallback)
    }
}

fn record_to_document(rec: &LrclibRecord, provider: &str) -> Option<LyricsDocument> {
    if let Some(ref synced) = rec.synced_lyrics {
        if let Ok(mut doc) = parse_lrc(synced, provider) {
            if !rec.track_name.trim().is_empty() {
                doc.matched_title = Some(rec.track_name.clone());
            }
            if !rec.artist_name.trim().is_empty() {
                doc.matched_artist = Some(rec.artist_name.clone());
            }
            doc.duration_secs = rec.duration_secs_rounded();
            return Some(doc);
        }
    }
    if let Some(ref plain) = rec.plain_lyrics {
        if let Some(mut doc) = parse_plain_lyrics(plain, provider) {
            if !rec.track_name.trim().is_empty() {
                doc.matched_title = Some(rec.track_name.clone());
            }
            if !rec.artist_name.trim().is_empty() {
                doc.matched_artist = Some(rec.artist_name.clone());
            }
            doc.duration_secs = rec.duration_secs_rounded();
            return Some(doc);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::LyricFormat;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    struct MockHttp {
        responses: Mutex<VecDeque<Result<(u16, String), LyricsError>>>,
        urls: Mutex<Vec<String>>,
    }

    impl MockHttp {
        fn new(items: Vec<Result<(u16, String), LyricsError>>) -> Self {
            Self {
                responses: Mutex::new(VecDeque::from(items)),
                urls: Mutex::new(Vec::new()),
            }
        }

        fn recorded_urls(&self) -> Vec<String> {
            self.urls.lock().expect("lock urls").clone()
        }
    }

    impl LyricsHttpClient for MockHttp {
        fn get_text(
            &self,
            url: &str,
            _headers: &[(&str, &str)],
        ) -> Result<(u16, String), LyricsError> {
            self.urls.lock().expect("lock urls").push(url.to_string());
            self.responses
                .lock()
                .expect("lock responses")
                .pop_front()
                .expect("unexpected HTTP call in mock")
        }

        fn post_text(
            &self,
            _url: &str,
            _headers: &[(&str, &str)],
            _body: &str,
        ) -> Result<(u16, String), LyricsError> {
            unreachable!("LRCLIB provider only uses GET")
        }
    }

    #[test]
    fn get_hit_returns_synced_lyrics_without_extra_search() {
        let mock = MockHttp::new(vec![Ok((
            200,
            r#"{
                "trackName": "All the Stars",
                "artistName": "Kendrick Lamar, SZA",
                "duration": 232.0,
                "instrumental": false,
                "syncedLyrics": "[00:10.00]Love, let's talk about love\n[00:15.00]Is it anything and everything"
            }"#
            .to_string(),
        ))]);

        let provider = LrclibProvider::new(mock).with_min_interval(Duration::ZERO);
        let query = TrackQuery {
            title: "All The Stars (feat. SZA) [Official Audio]".to_string(),
            artist: "Kendrick Lamar, SZA - Topic".to_string(),
            album: None,
            duration_secs: Some(232),
            track_id: None,
        };

        let doc = provider
            .fetch(&query)
            .expect("fetch succeeds")
            .expect("document found");
        assert_eq!(doc.provider, "lrclib");
        assert_eq!(doc.format, LyricFormat::LineSynced);
        assert_eq!(doc.lines.len(), 2);
        assert_eq!(provider.client.recorded_urls().len(), 1);
    }

    #[test]
    fn falls_back_to_search_and_picks_duration_matched_synced_candidate() {
        let mock = MockHttp::new(vec![
            Ok((404, r#"{"statusCode":404}"#.to_string())),
            Ok((
                200,
                r#"[
                    {
                        "trackName": "Nightglow (Live at Stadium)",
                        "artistName": "Test Artist",
                        "duration": 290.0,
                        "syncedLyrics": "[00:05.00]Wrong live version"
                    },
                    {
                        "trackName": "Nightglow (2022 Remaster)",
                        "artistName": "Test Artist",
                        "duration": 201.0,
                        "syncedLyrics": "[00:12.00]Right synced line"
                    }
                ]"#
                .to_string(),
            )),
        ]);

        let provider = LrclibProvider::new(mock).with_min_interval(Duration::ZERO);
        let query = TrackQuery {
            title: "Nightglow".to_string(),
            artist: "Test Artist".to_string(),
            album: None,
            duration_secs: Some(200),
            track_id: None,
        };

        let doc = provider
            .fetch(&query)
            .expect("fetch succeeds")
            .expect("matched candidate");
        assert_eq!(doc.lines[0].text, "Right synced line");
        assert_eq!(provider.client.recorded_urls().len(), 2);
    }

    #[test]
    fn stops_immediately_on_http_429_rate_limit() {
        let mock = MockHttp::new(vec![Ok((429, "Too Many Requests".to_string()))]);
        let provider = LrclibProvider::new(mock).with_min_interval(Duration::ZERO);
        let query = TrackQuery {
            title: "Song".to_string(),
            artist: "Artist".to_string(),
            album: None,
            duration_secs: Some(180),
            track_id: None,
        };

        let err = provider.fetch(&query).expect_err("must stop on 429");
        assert!(matches!(err, LyricsError::RateLimited));
        assert_eq!(provider.client.recorded_urls().len(), 1);
    }
}
