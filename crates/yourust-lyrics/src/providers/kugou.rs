//! Optional Kugou Music KRC/LRC word-synchronized lyrics provider (disabled by default).

use crate::http::LyricsHttpClient;
use crate::krc::{parse_krc_bytes, parse_krc_text};
use crate::lrc::parse_lrc;
use crate::matching::{normalize_artist, normalize_title, score_candidate, MatchCandidate};
use crate::model::{LyricsDocument, LyricsError, LyricsProvider, TrackQuery};
use crate::util::{decode_base64, percent_encode, RateGate};
use log::{debug, warn};
use serde::Deserialize;
use std::time::Duration;

const KUGOU_SEARCH_URL: &str = "https://lyrics.kugou.com/search";
const KUGOU_DOWNLOAD_URL: &str = "https://lyrics.kugou.com/download";

#[derive(Debug, Deserialize)]
struct KugouSearchResp {
    #[serde(default)]
    candidates: Vec<KugouCandidate>,
}

#[derive(Debug, Deserialize)]
struct KugouCandidate {
    #[serde(default)]
    id: String,
    #[serde(default)]
    accesskey: String,
    #[serde(default)]
    song: String,
    #[serde(default)]
    singer: String,
    #[serde(default)]
    duration: Option<u64>,
}

impl KugouCandidate {
    fn duration_secs(&self) -> Option<u32> {
        self.duration.map(|ms| ((ms + 500) / 1000) as u32)
    }
}

#[derive(Debug, Deserialize)]
struct KugouDownloadResp {
    #[serde(default)]
    content: Option<String>,
}

/// Optional Kugou Music provider returning decrypted KRC word-synced lyrics and translations.
pub struct KugouProvider<C: LyricsHttpClient> {
    client: C,
    gate: RateGate,
}

impl<C: LyricsHttpClient> KugouProvider<C> {
    /// Creates a [`KugouProvider`] with a 600 ms minimum request interval.
    pub fn new(client: C) -> Self {
        Self {
            client,
            gate: RateGate::new(Duration::from_millis(600)),
        }
    }

    /// Overrides the rate-limit interval (useful for unit tests).
    pub fn with_min_interval(mut self, interval: Duration) -> Self {
        self.gate.set_min_interval(interval);
        self
    }

    fn search_candidate(
        &self,
        query: &TrackQuery,
    ) -> Result<Option<(String, String)>, LyricsError> {
        let norm_title = normalize_title(&query.title);
        let norm_artist = normalize_artist(&query.artist);
        let keyword = format!("{norm_artist} - {norm_title}").trim().to_string();
        if norm_title.is_empty() || norm_artist.is_empty() {
            return Ok(None);
        }

        let mut url = format!(
            "{KUGOU_SEARCH_URL}?ver=1&man=yes&client=pc&keyword={}",
            percent_encode(&keyword)
        );
        if let Some(dur) = query.duration_secs {
            url.push_str(&format!("&duration={}", u64::from(dur) * 1000));
        }

        self.gate.acquire();
        let (status, body) = self
            .client
            .get_text(&url, &[("Accept", "application/json")])?;
        if status == 429 {
            return Err(LyricsError::RateLimited);
        }
        if status != 200 {
            debug!("Kugou search returned HTTP {status}");
            return Ok(None);
        }

        let parsed: KugouSearchResp = match serde_json::from_str(&body) {
            Ok(p) => p,
            Err(err) => {
                warn!("Kugou search JSON parse failed: {err}");
                return Ok(None);
            }
        };

        let mut best: Option<(f64, String, String)> = None;
        for item in &parsed.candidates {
            if item.id.is_empty() || item.accesskey.is_empty() {
                continue;
            }
            let cand = MatchCandidate {
                title: &item.song,
                artist: &item.singer,
                duration_secs: item.duration_secs(),
                has_synced: true,
            };
            let score = score_candidate(query, &cand);
            if score.accepted && best.as_ref().is_none_or(|(b, _, _)| score.total > *b) {
                best = Some((score.total, item.id.clone(), item.accesskey.clone()));
            }
        }

        Ok(best.map(|(_, id, key)| (id, key)))
    }
}

impl<C: LyricsHttpClient> LyricsProvider for KugouProvider<C> {
    fn name(&self) -> &'static str {
        "kugou"
    }

    fn is_unofficial(&self) -> bool {
        true
    }

    fn supports_word_sync(&self) -> bool {
        true
    }

    fn fetch(&self, query: &TrackQuery) -> Result<Option<LyricsDocument>, LyricsError> {
        let Some((id, accesskey)) = self.search_candidate(query)? else {
            return Ok(None);
        };

        let url = format!(
            "{KUGOU_DOWNLOAD_URL}?ver=1&client=pc&id={}&accesskey={}&fmt=krc&charset=utf8",
            percent_encode(&id),
            percent_encode(&accesskey)
        );
        self.gate.acquire();
        let (status, body) = self
            .client
            .get_text(&url, &[("Accept", "application/json")])?;
        if status == 429 {
            return Err(LyricsError::RateLimited);
        }
        if status != 200 {
            debug!("Kugou download endpoint returned HTTP {status}");
            return Ok(None);
        }

        let payload: KugouDownloadResp = match serde_json::from_str(&body) {
            Ok(p) => p,
            Err(err) => {
                warn!("Kugou download JSON parse failed: {err}");
                return Ok(None);
            }
        };

        let Some(b64_content) = payload
            .content
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Ok(None);
        };

        let raw_bytes = decode_base64(b64_content)?;
        let mut doc = if raw_bytes.starts_with(b"krc1") {
            parse_krc_bytes(&raw_bytes, self.name())?
        } else {
            let utf8 = String::from_utf8(raw_bytes)
                .map_err(|e| LyricsError::Parse(format!("Kugou lyric not UTF-8: {e}")))?;
            parse_krc_text(&utf8, self.name()).or_else(|_| parse_lrc(&utf8, self.name()))?
        };

        doc.duration_secs = query.duration_secs;
        Ok(Some(doc))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::LyricFormat;
    use miniz_oxide::deflate::compress_to_vec_zlib;
    use serde_json::json;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    struct MockKugouHttp {
        responses: Mutex<VecDeque<Result<(u16, String), LyricsError>>>,
    }

    impl LyricsHttpClient for MockKugouHttp {
        fn get_text(
            &self,
            _url: &str,
            _headers: &[(&str, &str)],
        ) -> Result<(u16, String), LyricsError> {
            self.responses
                .lock()
                .expect("lock")
                .pop_front()
                .expect("expected GET")
        }

        fn post_text(
            &self,
            _url: &str,
            _headers: &[(&str, &str)],
            _body: &str,
        ) -> Result<(u16, String), LyricsError> {
            unreachable!("Kugou provider only uses GET")
        }
    }

    fn encode_b64(bytes: &[u8]) -> String {
        const TBL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let b0 = chunk[0];
            let b1 = *chunk.get(1).unwrap_or(&0);
            let b2 = *chunk.get(2).unwrap_or(&0);
            out.push(char::from(TBL[(b0 >> 2) as usize]));
            out.push(char::from(TBL[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize]));
            out.push(if chunk.len() > 1 {
                char::from(TBL[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize])
            } else {
                '='
            });
            out.push(if chunk.len() > 2 {
                char::from(TBL[(b2 & 0x3f) as usize])
            } else {
                '='
            });
        }
        out
    }

    #[test]
    fn searches_downloads_and_decrypts_krc1_payload() {
        const KEY: [u8; 16] = [
            64, 71, 97, 119, 94, 50, 116, 71, 81, 54, 49, 45, 206, 210, 110, 105,
        ];
        let krc_plain = "[1000,1200]<0,500,0>Sky<500,700,0>line\n";
        let compressed = compress_to_vec_zlib(krc_plain.as_bytes(), 6);
        let mut krc_bin = b"krc1".to_vec();
        for (i, b) in compressed.into_iter().enumerate() {
            krc_bin.push(b ^ KEY[i % KEY.len()]);
        }

        let search_json = json!({
            "candidates": [
                {
                    "id": "k1",
                    "accesskey": "acc1",
                    "song": "Skyline",
                    "singer": "Tester",
                    "duration": 180_000
                }
            ]
        })
        .to_string();

        let dl_json = json!({
            "content": encode_b64(&krc_bin)
        })
        .to_string();

        let provider = KugouProvider::new(MockKugouHttp {
            responses: Mutex::new(VecDeque::from(vec![
                Ok((200, search_json)),
                Ok((200, dl_json)),
            ])),
        })
        .with_min_interval(Duration::ZERO);

        let query = TrackQuery {
            title: "Skyline".to_string(),
            artist: "Tester".to_string(),
            album: None,
            duration_secs: Some(180),
            track_id: None,
        };

        let doc = provider
            .fetch(&query)
            .expect("fetch succeeds")
            .expect("doc present");
        assert_eq!(doc.provider, "kugou");
        assert_eq!(doc.format, LyricFormat::WordSynced);
        assert_eq!(doc.lines[0].text, "Skyline");
        assert_eq!(doc.lines[0].words.len(), 2);
    }
}
