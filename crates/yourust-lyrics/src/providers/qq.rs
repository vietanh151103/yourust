//! Optional QQ Music QRC/LRC + translation lyrics provider (disabled by default).

use crate::http::LyricsHttpClient;
use crate::lrc::parse_lrc;
use crate::matching::{normalize_artist, normalize_title, score_candidate, MatchCandidate};
use crate::model::{LyricsDocument, LyricsError, LyricsProvider, TrackQuery};
use crate::qrc::parse_qrc;
use crate::util::{decode_base64, merge_translation_lrc, percent_encode, RateGate};
use log::{debug, warn};
use serde::Deserialize;
use serde_json::json;
use std::time::Duration;

const QQ_SEARCH_URL: &str = "https://u.y.qq.com/cgi-bin/musicu.fcg";
const QQ_LYRIC_URL: &str = "https://c.y.qq.com/lyric/fcgi-bin/fcg_query_lyric_new.fcg";

#[derive(Debug, Deserialize)]
struct QqSearchEnvelope {
    req_1: Option<QqReqBlock>,
    data: Option<QqSongHolder>,
}

#[derive(Debug, Deserialize)]
struct QqReqBlock {
    data: Option<QqReqData>,
}

#[derive(Debug, Deserialize)]
struct QqReqData {
    body: Option<QqSongHolder>,
}

#[derive(Debug, Deserialize)]
struct QqSongHolder {
    song: Option<QqSongList>,
}

#[derive(Debug, Deserialize)]
struct QqSongList {
    #[serde(default)]
    list: Vec<QqSongItem>,
}

#[derive(Debug, Deserialize)]
struct QqSongItem {
    #[serde(default)]
    mid: String,
    #[serde(default)]
    songmid: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    songname: String,
    #[serde(default)]
    singer: Vec<QqSinger>,
    #[serde(default)]
    interval: Option<u32>,
}

impl QqSongItem {
    fn song_mid(&self) -> &str {
        if !self.mid.is_empty() {
            &self.mid
        } else {
            &self.songmid
        }
    }

    fn song_title(&self) -> &str {
        if !self.title.is_empty() {
            &self.title
        } else if !self.name.is_empty() {
            &self.name
        } else {
            &self.songname
        }
    }

    fn artists_joined(&self) -> String {
        self.singer
            .iter()
            .map(|s| s.name.trim())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[derive(Debug, Deserialize)]
struct QqSinger {
    #[serde(default)]
    name: String,
}

#[derive(Debug, Deserialize)]
struct QqLyricResponse {
    #[serde(default)]
    lyric: Option<String>,
    #[serde(default)]
    trans: Option<String>,
}

/// Optional QQ Music provider returning QRC word-synced or LRC lyrics plus translations.
pub struct QqMusicProvider<C: LyricsHttpClient> {
    client: C,
    gate: RateGate,
}

impl<C: LyricsHttpClient> QqMusicProvider<C> {
    /// Creates a [`QqMusicProvider`] with a 600 ms minimum interval between requests.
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

    fn search_mid(&self, query: &TrackQuery) -> Result<Option<String>, LyricsError> {
        let norm_title = normalize_title(&query.title);
        let norm_artist = normalize_artist(&query.artist);
        let keyword = format!("{norm_title} {norm_artist}").trim().to_string();
        if keyword.is_empty() {
            return Ok(None);
        }

        let body = json!({
            "comm": { "ct": 19, "cv": 1859 },
            "req_1": {
                "method": "DoSearchForQQMusicDesktop",
                "module": "music.search.SearchCgiService",
                "param": {
                    "grp": 1,
                    "num_per_page": 8,
                    "page_num": 1,
                    "query": keyword,
                    "search_type": 0
                }
            }
        });

        self.gate.acquire();
        let (status, resp_body) = self.client.post_text(
            QQ_SEARCH_URL,
            &[
                ("Content-Type", "application/json; charset=utf-8"),
                ("Referer", "https://y.qq.com/"),
                ("Accept", "application/json"),
            ],
            &serde_json::to_string(&body)?,
        )?;
        if status == 429 {
            return Err(LyricsError::RateLimited);
        }
        if status != 200 {
            debug!("QQ Music search returned HTTP {status}");
            return Ok(None);
        }

        let env: QqSearchEnvelope = match serde_json::from_str(&resp_body) {
            Ok(parsed) => parsed,
            Err(err) => {
                warn!("QQ Music search JSON parse failed: {err}");
                return Ok(None);
            }
        };

        let items = env
            .req_1
            .and_then(|r| r.data)
            .and_then(|d| d.body)
            .or(env.data)
            .and_then(|b| b.song)
            .map(|s| s.list)
            .unwrap_or_default();

        let mut best: Option<(f64, String)> = None;
        for item in &items {
            let mid = item.song_mid();
            if mid.is_empty() {
                continue;
            }
            let artist_str = item.artists_joined();
            let cand = MatchCandidate {
                title: item.song_title(),
                artist: &artist_str,
                duration_secs: item.interval,
                has_synced: true,
            };
            let score = score_candidate(query, &cand);
            if score.accepted && best.as_ref().is_none_or(|(b, _)| score.total > *b) {
                best = Some((score.total, mid.to_string()));
            }
        }

        Ok(best.map(|(_, mid)| mid))
    }
}

impl<C: LyricsHttpClient> LyricsProvider for QqMusicProvider<C> {
    fn name(&self) -> &'static str {
        "qq_music"
    }

    fn is_unofficial(&self) -> bool {
        true
    }

    fn supports_word_sync(&self) -> bool {
        true
    }

    fn fetch(&self, query: &TrackQuery) -> Result<Option<LyricsDocument>, LyricsError> {
        let Some(mid) = self.search_mid(query)? else {
            return Ok(None);
        };

        let url = format!(
            "{QQ_LYRIC_URL}?songmid={}&format=json&nobase64=0",
            percent_encode(&mid)
        );
        self.gate.acquire();
        let (status, resp_body) = self.client.get_text(
            &url,
            &[
                ("Referer", "https://y.qq.com/"),
                ("Accept", "application/json"),
            ],
        )?;
        if status == 429 {
            return Err(LyricsError::RateLimited);
        }
        if status != 200 {
            debug!("QQ Music lyric endpoint returned HTTP {status}");
            return Ok(None);
        }

        let payload: QqLyricResponse = match serde_json::from_str(&resp_body) {
            Ok(parsed) => parsed,
            Err(err) => {
                warn!("QQ Music lyric JSON parse failed: {err}");
                return Ok(None);
            }
        };

        let Some(raw_b64) = payload
            .lyric
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Ok(None);
        };
        let raw_bytes = decode_base64(raw_b64)?;
        let raw_text = String::from_utf8(raw_bytes)
            .map_err(|e| LyricsError::Parse(format!("QQ Music lyric not UTF-8: {e}")))?;

        let mut doc = if looks_like_qrc(&raw_text) {
            parse_qrc(&raw_text, self.name())?
        } else {
            parse_lrc(&raw_text, self.name())?
        };

        if let Some(trans_b64) = payload
            .trans
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if let Ok(trans_bytes) = decode_base64(trans_b64) {
                if let Ok(trans_text) = String::from_utf8(trans_bytes) {
                    merge_translation_lrc(&mut doc, &trans_text);
                }
            }
        }

        doc.duration_secs = query.duration_secs;
        Ok(Some(doc))
    }
}

fn looks_like_qrc(text: &str) -> bool {
    text.contains("LyricContent")
        || text.lines().any(|line| {
            line.trim_start().starts_with('[') && line.contains(',') && line.contains('(')
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::LyricFormat;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    struct MockQqHttp {
        responses: Mutex<VecDeque<Result<(u16, String), LyricsError>>>,
    }

    impl MockQqHttp {
        fn new(items: Vec<Result<(u16, String), LyricsError>>) -> Self {
            Self {
                responses: Mutex::new(VecDeque::from(items)),
            }
        }
    }

    impl LyricsHttpClient for MockQqHttp {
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
            self.responses
                .lock()
                .expect("lock")
                .pop_front()
                .expect("expected POST")
        }
    }

    fn b64(s: &str) -> String {
        const TBL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in s.as_bytes().chunks(3) {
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
    fn searches_and_parses_qrc_with_translation_from_qq_mock() {
        let qrc = "[1000,1500]Hello (1000,700)world(1700,800)";
        let trans = "[00:01.00]Xin chào thế giới";
        let search_json = json!({
            "req_1": {
                "data": {
                    "body": {
                        "song": {
                            "list": [
                                {
                                    "mid": "wrong_dur",
                                    "title": "Hello World",
                                    "singer": [{"name": "Tester"}],
                                    "interval": 250
                                },
                                {
                                    "mid": "good_mid",
                                    "title": "Hello World (Remastered)",
                                    "singer": [{"name": "Tester"}],
                                    "interval": 180
                                }
                            ]
                        }
                    }
                }
            }
        })
        .to_string();

        let lyric_json = json!({
            "lyric": b64(qrc),
            "trans": b64(trans)
        })
        .to_string();

        let provider = QqMusicProvider::new(MockQqHttp::new(vec![
            Ok((200, search_json)),
            Ok((200, lyric_json)),
        ]))
        .with_min_interval(Duration::ZERO);

        let query = TrackQuery {
            title: "Hello World".to_string(),
            artist: "Tester".to_string(),
            album: None,
            duration_secs: Some(180),
            track_id: None,
        };

        let doc = provider
            .fetch(&query)
            .expect("fetch succeeds")
            .expect("doc present");
        assert_eq!(doc.provider, "qq_music");
        assert_eq!(doc.format, LyricFormat::WordSynced);
        assert_eq!(doc.lines[0].text, "Hello world");
        assert_eq!(
            doc.lines[0].translation.as_deref(),
            Some("Xin chào thế giới")
        );
    }
}
