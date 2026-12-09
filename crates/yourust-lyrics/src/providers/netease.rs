//! Optional NetEase Cloud Music YRC/LRC + translation lyrics provider (disabled by default).

use crate::http::LyricsHttpClient;
use crate::lrc::parse_lrc;
use crate::matching::{normalize_artist, normalize_title, score_candidate, MatchCandidate};
use crate::model::{LyricsDocument, LyricsError, LyricsProvider, TrackQuery};
use crate::util::{merge_roman_lrc, merge_translation_lrc, percent_encode, RateGate};
use crate::yrc::parse_yrc;
use log::{debug, warn};
use serde::Deserialize;
use std::time::Duration;

const NETEASE_SEARCH_URL: &str = "https://music.163.com/api/cloudsearch/pc";
const NETEASE_LYRIC_URL: &str = "https://music.163.com/api/song/lyric/v1";

#[derive(Debug, Deserialize)]
struct NeteaseSearchResp {
    result: Option<NeteaseSearchResult>,
}

#[derive(Debug, Deserialize)]
struct NeteaseSearchResult {
    #[serde(default)]
    songs: Vec<NeteaseSong>,
}

#[derive(Debug, Deserialize)]
struct NeteaseSong {
    #[serde(default)]
    id: u64,
    #[serde(default)]
    name: String,
    #[serde(default)]
    ar: Vec<NeteaseArtist>,
    #[serde(default)]
    artists: Vec<NeteaseArtist>,
    #[serde(default)]
    dt: Option<u64>,
    #[serde(default)]
    duration: Option<u64>,
}

impl NeteaseSong {
    fn artists_joined(&self) -> String {
        let list = if !self.ar.is_empty() {
            &self.ar
        } else {
            &self.artists
        };
        list.iter()
            .map(|a| a.name.trim())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn duration_secs(&self) -> Option<u32> {
        self.dt
            .or(self.duration)
            .map(|ms| ((ms + 500) / 1000) as u32)
    }
}

#[derive(Debug, Deserialize)]
struct NeteaseArtist {
    #[serde(default)]
    name: String,
}

#[derive(Debug, Deserialize)]
struct NeteaseLyricResp {
    yrc: Option<NeteaseLyricField>,
    lrc: Option<NeteaseLyricField>,
    tlyric: Option<NeteaseLyricField>,
    romalrc: Option<NeteaseLyricField>,
}

#[derive(Debug, Deserialize)]
struct NeteaseLyricField {
    #[serde(default)]
    lyric: Option<String>,
}

/// Optional NetEase Cloud Music provider returning YRC word-synced or LRC lyrics + translations.
pub struct NeteaseProvider<C: LyricsHttpClient> {
    client: C,
    gate: RateGate,
}

impl<C: LyricsHttpClient> NeteaseProvider<C> {
    /// Creates a [`NeteaseProvider`] with a 600 ms minimum request interval.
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

    fn search_song_id(&self, query: &TrackQuery) -> Result<Option<u64>, LyricsError> {
        let norm_title = normalize_title(&query.title);
        let norm_artist = normalize_artist(&query.artist);
        let keyword = format!("{norm_title} {norm_artist}").trim().to_string();
        if keyword.is_empty() {
            return Ok(None);
        }

        let form = format!("s={}&type=1&limit=8", percent_encode(&keyword));
        self.gate.acquire();
        let (status, body) = self.client.post_text(
            NETEASE_SEARCH_URL,
            &[
                ("Content-Type", "application/x-www-form-urlencoded"),
                ("Referer", "https://music.163.com/"),
                ("Accept", "application/json"),
            ],
            &form,
        )?;
        if status == 429 {
            return Err(LyricsError::RateLimited);
        }
        if status != 200 {
            debug!("NetEase search returned HTTP {status}");
            return Ok(None);
        }

        let parsed: NeteaseSearchResp = match serde_json::from_str(&body) {
            Ok(p) => p,
            Err(err) => {
                warn!("NetEase search JSON parse failed: {err}");
                return Ok(None);
            }
        };

        let songs = parsed.result.map(|r| r.songs).unwrap_or_default();
        let mut best: Option<(f64, u64)> = None;
        for song in &songs {
            if song.id == 0 {
                continue;
            }
            let artists = song.artists_joined();
            let cand = MatchCandidate {
                title: &song.name,
                artist: &artists,
                duration_secs: song.duration_secs(),
                has_synced: true,
            };
            let score = score_candidate(query, &cand);
            if score.accepted && best.is_none_or(|(b, _)| score.total > b) {
                best = Some((score.total, song.id));
            }
        }

        Ok(best.map(|(_, id)| id))
    }
}

impl<C: LyricsHttpClient> LyricsProvider for NeteaseProvider<C> {
    fn name(&self) -> &'static str {
        "netease"
    }

    fn is_unofficial(&self) -> bool {
        true
    }

    fn supports_word_sync(&self) -> bool {
        true
    }

    fn fetch(&self, query: &TrackQuery) -> Result<Option<LyricsDocument>, LyricsError> {
        let Some(song_id) = self.search_song_id(query)? else {
            return Ok(None);
        };

        let url = format!(
            "{NETEASE_LYRIC_URL}?id={song_id}&cp=false&tv=0&lv=0&rv=0&kv=0&yv=0&ytv=0&yrv=0"
        );
        self.gate.acquire();
        let (status, body) = self.client.get_text(
            &url,
            &[
                ("Referer", "https://music.163.com/"),
                ("Accept", "application/json"),
            ],
        )?;
        if status == 429 {
            return Err(LyricsError::RateLimited);
        }
        if status != 200 {
            debug!("NetEase lyric endpoint returned HTTP {status}");
            return Ok(None);
        }

        let payload: NeteaseLyricResp = match serde_json::from_str(&body) {
            Ok(p) => p,
            Err(err) => {
                warn!("NetEase lyric JSON parse failed: {err}");
                return Ok(None);
            }
        };

        let yrc_text = payload
            .yrc
            .and_then(|f| f.lyric)
            .filter(|s| !s.trim().is_empty());
        let lrc_text = payload
            .lrc
            .and_then(|f| f.lyric)
            .filter(|s| !s.trim().is_empty());

        let mut doc = if let Some(ref yrc) = yrc_text {
            match parse_yrc(yrc, self.name()) {
                Ok(parsed) => parsed,
                Err(_) => match lrc_text.as_deref() {
                    Some(lrc) => parse_lrc(lrc, self.name())?,
                    None => return Ok(None),
                },
            }
        } else if let Some(ref lrc) = lrc_text {
            parse_lrc(lrc, self.name())?
        } else {
            return Ok(None);
        };

        if let Some(trans) = payload.tlyric.and_then(|f| f.lyric) {
            merge_translation_lrc(&mut doc, &trans);
        }
        if let Some(roman) = payload.romalrc.and_then(|f| f.lyric) {
            merge_roman_lrc(&mut doc, &roman);
        }

        doc.duration_secs = query.duration_secs;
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

    struct MockNeteaseHttp {
        responses: Mutex<VecDeque<Result<(u16, String), LyricsError>>>,
    }

    impl LyricsHttpClient for MockNeteaseHttp {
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

    #[test]
    fn searches_and_parses_yrc_with_translation_and_roman_layers() {
        let search_json = json!({
            "result": {
                "songs": [
                    {
                        "id": 42,
                        "name": "Dream",
                        "ar": [{"name": "Artist"}],
                        "dt": 180_000
                    }
                ]
            }
        })
        .to_string();

        let lyric_json = json!({
            "yrc": { "lyric": "[5000,1500](5000,500,0)꿈(5500,700,0)속" },
            "tlyric": { "lyric": "[00:05.00]Trong giấc mơ" },
            "romalrc": { "lyric": "[00:05.00]kkumsok" }
        })
        .to_string();

        let provider = NeteaseProvider::new(MockNeteaseHttp {
            responses: Mutex::new(VecDeque::from(vec![
                Ok((200, search_json)),
                Ok((200, lyric_json)),
            ])),
        })
        .with_min_interval(Duration::ZERO);

        let query = TrackQuery {
            title: "Dream".to_string(),
            artist: "Artist".to_string(),
            album: None,
            duration_secs: Some(180),
            track_id: None,
        };

        let doc = provider
            .fetch(&query)
            .expect("fetch succeeds")
            .expect("doc present");
        assert_eq!(doc.provider, "netease");
        assert_eq!(doc.format, LyricFormat::WordSynced);
        assert_eq!(doc.lines[0].text, "꿈속");
        assert_eq!(doc.lines[0].translation.as_deref(), Some("Trong giấc mơ"));
        assert_eq!(doc.lines[0].roman.as_deref(), Some("kkumsok"));
    }
}
