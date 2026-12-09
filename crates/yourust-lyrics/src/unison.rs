//! Unison (`https://unison.betterlyrics.org`) word-synced TTML lyrics provider by YouTube `videoId`.

use crate::http::LyricsHttpClient;
use crate::lrc::{parse_lrc, parse_plain_lyrics};
use crate::model::{LyricsDocument, LyricsError, LyricsProvider, TrackQuery};
use crate::ttml::parse_ttml;
use crate::util::{percent_encode, RateGate};
use log::{debug, warn};
use serde::Deserialize;
use std::time::Duration;

const UNISON_BASE_URL: &str = "https://unison.betterlyrics.org/lyrics";

#[derive(Debug, Deserialize)]
struct UnisonResponse {
    #[serde(default)]
    success: bool,
    #[serde(default)]
    data: Option<UnisonData>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UnisonData {
    #[serde(default)]
    song: Option<String>,
    #[serde(default)]
    artist: Option<String>,
    #[serde(default)]
    lyrics: Option<String>,
    #[serde(default)]
    format: Option<String>,
    #[serde(default)]
    submitter: Option<UnisonSubmitter>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UnisonSubmitter {
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    key_id: Option<String>,
}

/// Lyrics provider querying the public Unison BetterLyrics API using YouTube `videoId`.
pub struct UnisonProvider<C: LyricsHttpClient> {
    client: C,
    gate: RateGate,
}

impl<C: LyricsHttpClient> UnisonProvider<C> {
    /// Creates a [`UnisonProvider`] using `client` with a 500 ms minimum request interval.
    pub fn new(client: C) -> Self {
        Self {
            client,
            gate: RateGate::new(Duration::from_millis(500)),
        }
    }

    /// Overrides the minimum interval between HTTP calls (useful for deterministic tests).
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
                (
                    "User-Agent",
                    "YouRust/0.1 (open-source desktop-music-client)",
                ),
            ],
        )?;
        if status == 429 {
            return Err(LyricsError::RateLimited);
        }
        Ok((status, body))
    }
}

impl<C: LyricsHttpClient> LyricsProvider for UnisonProvider<C> {
    fn name(&self) -> &'static str {
        "unison"
    }

    fn supports_word_sync(&self) -> bool {
        true
    }

    fn fetch(&self, query: &TrackQuery) -> Result<Option<LyricsDocument>, LyricsError> {
        let Some(video_id) = query
            .track_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Ok(None);
        };

        let url = format!("{UNISON_BASE_URL}?v={}", percent_encode(video_id));
        let (status, body) = self.get_json(&url)?;
        if status != 200 {
            debug!("Unison returned HTTP {status} for `{video_id}`");
            return Ok(None);
        }

        let parsed: UnisonResponse = match serde_json::from_str(&body) {
            Ok(v) => v,
            Err(err) => {
                warn!("failed to decode Unison response for `{video_id}`: {err}");
                return Ok(None);
            }
        };
        if !parsed.success {
            return Ok(None);
        }
        let Some(data) = parsed.data else {
            return Ok(None);
        };
        let Some(raw_lyrics) = data
            .lyrics
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Ok(None);
        };

        let fmt_lower = data
            .format
            .as_deref()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();

        let mut doc = if fmt_lower == "ttml" || raw_lyrics.starts_with('<') {
            parse_ttml(raw_lyrics, self.name())?
        } else if fmt_lower == "lrc" {
            parse_lrc(raw_lyrics, self.name())?
        } else {
            match parse_plain_lyrics(raw_lyrics, self.name()) {
                Some(d) => d,
                None => return Ok(None),
            }
        };

        doc.matched_title = data
            .song
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        doc.matched_artist = data
            .artist
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let submitter_name = data
            .submitter
            .and_then(|s| s.display_name)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        doc.attribution = Some(match submitter_name {
            Some(name) => format!("Unison • đóng góp bởi {name}"),
            None => "Unison (unison.betterlyrics.org)".to_string(),
        });

        Ok(Some(doc))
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
                .unwrap_or_else(|| {
                    Err(LyricsError::Http(
                        "unexpected extra HTTP request".to_string(),
                    ))
                })
        }

        fn post_text(
            &self,
            _url: &str,
            _headers: &[(&str, &str)],
            _body: &str,
        ) -> Result<(u16, String), LyricsError> {
            Err(LyricsError::Http("unused in unison tests".to_string()))
        }
    }

    #[test]
    fn fetches_word_synced_ttml_from_unison_with_submitter_attribution() {
        let ttml = r#"<tt xmlns="http://www.w3.org/ns/ttml"><body><div>
            <p begin="00:01.000" end="00:04.000">
                <span begin="00:01.000" end="00:02.000">Hello </span>
                <span begin="00:02.000" end="00:04.000">world</span>
            </p>
        </div></body></tt>"#;
        let body = json!({
            "success": true,
            "data": {
                "videoId": "Ugr4KKK_SqY",
                "song": "Explorer",
                "artist": "Justice",
                "format": "ttml",
                "syncType": "richsync",
                "lyrics": ttml,
                "submitter": {
                    "keyId": "cur_1",
                    "displayName": "MinhCurator"
                }
            }
        });

        let http = QueueMockHttp::new(vec![Ok((200, body.to_string()))]);
        let provider = UnisonProvider::new(http).with_min_interval(Duration::ZERO);
        let query = TrackQuery {
            title: "Explorer".to_string(),
            artist: "Justice".to_string(),
            album: None,
            duration_secs: Some(249),
            track_id: Some("Ugr4KKK_SqY".to_string()),
        };

        let doc = provider
            .fetch(&query)
            .expect("unison fetch")
            .expect("word synced doc");
        assert_eq!(doc.provider, "unison");
        assert_eq!(doc.format, LyricFormat::WordSynced);
        assert_eq!(doc.lines.len(), 1);
        assert_eq!(doc.lines[0].words.len(), 2);
        assert_eq!(doc.matched_title.as_deref(), Some("Explorer"));
        assert_eq!(doc.matched_artist.as_deref(), Some("Justice"));
        assert_eq!(
            doc.attribution.as_deref(),
            Some("Unison • đóng góp bởi MinhCurator")
        );
    }

    #[test]
    fn parses_unison_lrc_and_skips_queries_without_track_id() {
        let http = QueueMockHttp::new(vec![Ok((
            200,
            json!({
                "success": true,
                "data": {
                    "song": "Test Song",
                    "artist": "Tester",
                    "format": "lrc",
                    "lyrics": "[00:05.00]First LRC line\n[00:10.00]Second line"
                }
            })
            .to_string(),
        ))]);
        let provider = UnisonProvider::new(http).with_min_interval(Duration::ZERO);

        let no_id_query = TrackQuery {
            title: "Test Song".to_string(),
            artist: "Tester".to_string(),
            album: None,
            duration_secs: Some(120),
            track_id: None,
        };
        assert!(provider.fetch(&no_id_query).expect("no-id ok").is_none());
        assert!(provider.client.calls().is_empty());

        let with_id_query = TrackQuery {
            track_id: Some("ABC123DEF45".to_string()),
            ..no_id_query
        };
        let doc = provider
            .fetch(&with_id_query)
            .expect("lrc fetch")
            .expect("lrc doc");
        assert_eq!(doc.format, LyricFormat::LineSynced);
        assert_eq!(
            doc.attribution.as_deref(),
            Some("Unison (unison.betterlyrics.org)")
        );
    }

    #[test]
    fn returns_none_on_404_or_unsuccessful_payload() {
        let http = QueueMockHttp::new(vec![
            Ok((404, "Not Found".to_string())),
            Ok((200, json!({ "success": false }).to_string())),
        ]);
        let provider = UnisonProvider::new(http).with_min_interval(Duration::ZERO);
        let query = TrackQuery {
            title: "Song".to_string(),
            artist: "Artist".to_string(),
            album: None,
            duration_secs: None,
            track_id: Some("MISSING_0001".to_string()),
        };

        assert!(provider.fetch(&query).expect("404 ok none").is_none());
        assert!(provider
            .fetch(&query)
            .expect("success=false ok none")
            .is_none());
    }

    #[test]
    fn stops_immediately_on_http_429_rate_limit() {
        let http = QueueMockHttp::new(vec![Ok((429, "Too Many Requests".to_string()))]);
        let provider = UnisonProvider::new(http).with_min_interval(Duration::ZERO);
        let query = TrackQuery {
            title: "Song".to_string(),
            artist: "Artist".to_string(),
            album: None,
            duration_secs: None,
            track_id: Some("RATE_429_01".to_string()),
        };

        let err = provider.fetch(&query).expect_err("expected 429 error");
        assert!(matches!(err, LyricsError::RateLimited));
    }
}
