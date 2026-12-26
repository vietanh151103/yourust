//! User-configurable custom HTTP lyrics provider supporting `.lrc`, TTML, plain text, and JSON.

use crate::http::LyricsHttpClient;
use crate::lrc::{parse_lrc, parse_plain_lyrics};
use crate::matching::{normalize_artist, normalize_title, score_candidate, MatchCandidate};
use crate::model::{
    LyricFormat, LyricLine, LyricsDocument, LyricsError, LyricsProvider, TrackQuery,
};
use crate::ttml::parse_ttml;
use crate::util::{merge_roman_lrc, merge_translation_lrc, percent_encode, RateGate};
use log::{debug, warn};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};
use std::time::Duration;

const DEFAULT_USER_AGENT: &str = "YouRust/2.2 (desktop-music-client)";
const DEFAULT_ACCEPT: &str = "application/json, application/ttml+xml, text/plain, */*";

/// User-defined settings for [`CustomLrcProvider`], loadable from `config.toml` or UI Settings.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomLrcConfig {
    /// Human-readable display name shown in Settings and the Now Playing lyrics source menu.
    pub name: String,
    /// HTTP/HTTPS URL template supporting `{title}`, `{artist}`, `{duration}`, `{album}`, `{track_id}`.
    pub url_template: String,
    /// Optional custom HTTP request headers (e.g. `Authorization`, `X-Api-Key`).
    pub headers: BTreeMap<String, String>,
}

impl CustomLrcConfig {
    /// Returns `true` when `url_template` is a non-empty `http://` or `https://` URL.
    pub fn is_configured(&self) -> bool {
        let trimmed = self.url_template.trim();
        trimmed.starts_with("http://") || trimmed.starts_with("https://")
    }

    /// Returns the user-configured display label, or `"Custom"` when blank.
    pub fn display_name(&self) -> &str {
        let trimmed = self.name.trim();
        if trimmed.is_empty() {
            "Custom"
        } else {
            trimmed
        }
    }

    /// Substitutes percent-encoded track fields into `url_template`.
    pub fn expand_url(&self, title: &str, artist: &str, query: &TrackQuery) -> Option<String> {
        if !self.is_configured() {
            return None;
        }
        let clean_title = title.trim();
        if clean_title.is_empty() {
            return None;
        }
        let clean_artist = artist.trim();
        let dur_str = query
            .duration_secs
            .filter(|d| *d > 0)
            .map(|d| d.to_string())
            .unwrap_or_default();
        let album_str = query.album.as_deref().unwrap_or("").trim();
        let id_str = query.track_id.as_deref().unwrap_or("").trim();

        let expanded = self
            .url_template
            .trim()
            .replace("{title}", &percent_encode(clean_title))
            .replace("{artist}", &percent_encode(clean_artist))
            .replace("{duration}", &percent_encode(&dur_str))
            .replace("{album}", &percent_encode(album_str))
            .replace("{track_id}", &percent_encode(id_str))
            .replace("{video_id}", &percent_encode(id_str));
        Some(expanded)
    }

    /// Parses optional headers from either a JSON object (`{"Key": "Val"}`) or `Key: Value` lines.
    pub fn parse_headers_input(raw: &str) -> BTreeMap<String, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return BTreeMap::new();
        }
        if trimmed.starts_with('{') {
            if let Ok(parsed) = serde_json::from_str::<BTreeMap<String, String>>(trimmed) {
                return parsed
                    .into_iter()
                    .filter_map(|(k, v)| sanitize_header_pair(&k, &v))
                    .collect();
            }
        }

        let mut map = BTreeMap::new();
        for line in trimmed.lines() {
            let clean = line.trim();
            if clean.is_empty() || clean.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = clean.split_once(':') {
                if let Some((sk, sv)) = sanitize_header_pair(k, v) {
                    map.insert(sk, sv);
                }
            }
        }
        map
    }

    /// Formats `headers` as `Key: Value` lines for the Settings UI editor.
    pub fn format_headers_input(headers: &BTreeMap<String, String>) -> String {
        headers
            .iter()
            .map(|(k, v)| format!("{k}: {v}"))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn sanitize_header_pair(key: &str, value: &str) -> Option<(String, String)> {
    let k: String = key
        .trim()
        .chars()
        .filter(|c| !matches!(c, '\r' | '\n' | '\0'))
        .collect();
    let v: String = value
        .trim()
        .chars()
        .filter(|c| !matches!(c, '\r' | '\n' | '\0'))
        .collect();
    if k.is_empty() || k.contains(':') {
        return None;
    }
    Some((k, v))
}

/// Custom user-configured HTTP lyrics provider returning `.lrc`, TTML, plain text, or JSON.
pub struct CustomLrcProvider<C: LyricsHttpClient> {
    client: C,
    config: Arc<RwLock<CustomLrcConfig>>,
    gate: RateGate,
}

impl<C: LyricsHttpClient> CustomLrcProvider<C> {
    /// Creates a [`CustomLrcProvider`] with an initial [`CustomLrcConfig`].
    pub fn new(client: C, config: CustomLrcConfig) -> Self {
        Self::with_shared_config(client, Arc::new(RwLock::new(config)))
    }

    /// Creates a [`CustomLrcProvider`] backed by a shared runtime-updatable config handle.
    pub fn with_shared_config(client: C, config: Arc<RwLock<CustomLrcConfig>>) -> Self {
        Self {
            client,
            config,
            gate: RateGate::new(Duration::from_millis(300)),
        }
    }

    /// Overrides the minimum interval between HTTP calls (useful for deterministic unit tests).
    pub fn with_min_interval(mut self, interval: Duration) -> Self {
        self.gate.set_min_interval(interval);
        self
    }

    /// Replaces the active provider configuration at runtime.
    pub fn set_config(&self, config: CustomLrcConfig) {
        let mut guard = match self.config.write() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        *guard = config;
    }

    /// Returns a snapshot of the current configuration.
    pub fn config(&self) -> CustomLrcConfig {
        match self.config.read() {
            Ok(g) => g.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    fn query_once(
        &self,
        cfg: &CustomLrcConfig,
        title: &str,
        artist: &str,
        query: &TrackQuery,
    ) -> Result<Option<LyricsDocument>, LyricsError> {
        let Some(url) = cfg.expand_url(title, artist, query) else {
            return Ok(None);
        };

        let mut owned_headers: Vec<(String, String)> = Vec::with_capacity(cfg.headers.len() + 2);
        let has_accept = cfg.headers.keys().any(|k| k.eq_ignore_ascii_case("accept"));
        let has_ua = cfg
            .headers
            .keys()
            .any(|k| k.eq_ignore_ascii_case("user-agent"));
        if !has_accept {
            owned_headers.push(("Accept".to_string(), DEFAULT_ACCEPT.to_string()));
        }
        if !has_ua {
            owned_headers.push(("User-Agent".to_string(), DEFAULT_USER_AGENT.to_string()));
        }
        for (k, v) in &cfg.headers {
            if let Some(pair) = sanitize_header_pair(k, v) {
                owned_headers.push(pair);
            }
        }
        let header_refs: Vec<(&str, &str)> = owned_headers
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();

        self.gate.acquire();
        let (status, body) = self.client.get_text(&url, &header_refs)?;
        if status == 429 {
            return Err(LyricsError::RateLimited);
        }
        if !(200..300).contains(&status) {
            debug!(
                "custom lyrics provider `{}` returned HTTP {status}",
                cfg.display_name()
            );
            return Ok(None);
        }
        parse_custom_payload(&body, cfg, query)
    }
}

impl<C: LyricsHttpClient> LyricsProvider for CustomLrcProvider<C> {
    fn name(&self) -> &'static str {
        "custom"
    }

    fn is_unofficial(&self) -> bool {
        false
    }

    fn fetch(&self, query: &TrackQuery) -> Result<Option<LyricsDocument>, LyricsError> {
        let cfg = self.config();
        if !cfg.is_configured() {
            return Ok(None);
        }

        let raw_title = query.title.trim();
        let raw_artist = query.artist.trim();
        if let Some(doc) = self.query_once(&cfg, raw_title, raw_artist, query)? {
            return Ok(Some(doc));
        }

        let norm_title = normalize_title(&query.title);
        let norm_artist = normalize_artist(&query.artist);
        if !norm_title.is_empty() && (norm_title != raw_title || norm_artist != raw_artist) {
            return self.query_once(&cfg, &norm_title, &norm_artist, query);
        }

        Ok(None)
    }
}

#[derive(Debug, Deserialize)]
struct NormalizedDocJson {
    #[serde(default)]
    format: Option<LyricFormat>,
    lines: Vec<LyricLine>,
    #[serde(default)]
    offset_ms: i64,
    #[serde(default)]
    matched_title: Option<String>,
    #[serde(default)]
    matched_artist: Option<String>,
    #[serde(default)]
    duration_secs: Option<u32>,
    #[serde(default)]
    language: Option<String>,
    #[serde(default)]
    attribution: Option<String>,
}

fn looks_like_html(trimmed: &str) -> bool {
    let head: String = trimmed.chars().take(64).collect();
    let lower = head.to_ascii_lowercase();
    lower.starts_with("<!doctype html") || lower.starts_with("<html")
}

fn non_empty_str<'a>(obj: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| {
        obj.get(*k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    })
}

fn parse_duration_field(obj: &Value) -> Option<u32> {
    for key in ["duration_secs", "durationSecs", "duration"] {
        if let Some(v) = obj.get(key) {
            if let Some(u) = v.as_u64() {
                return u32::try_from(u).ok();
            }
            if let Some(f) = v.as_f64() {
                if f.is_finite() && f >= 0.0 {
                    return Some(f.round() as u32);
                }
            }
        }
    }
    None
}

fn parse_json_object_record(
    obj: &Value,
    cfg: &CustomLrcConfig,
) -> Result<Option<LyricsDocument>, LyricsError> {
    if obj.get("success").and_then(Value::as_bool) == Some(false) {
        return Ok(None);
    }

    let container = if obj.get("lines").is_none() {
        obj.get("data").filter(|d| d.is_object()).unwrap_or(obj)
    } else {
        obj
    };

    if container.get("lines").is_some_and(Value::is_array) {
        let parsed: NormalizedDocJson = match serde_json::from_value(container.clone()) {
            Ok(v) => v,
            Err(err) => {
                warn!("failed to decode custom normalized lines JSON: {err}");
                return Ok(None);
            }
        };
        if parsed.lines.is_empty() {
            return Ok(None);
        }
        let format = parsed.format.unwrap_or_else(|| {
            if parsed.lines.iter().any(|l| !l.words.is_empty()) {
                LyricFormat::WordSynced
            } else if parsed
                .lines
                .iter()
                .any(|l| l.start_ms > 0 || l.end_ms.is_some())
            {
                LyricFormat::LineSynced
            } else {
                LyricFormat::Plain
            }
        });
        return Ok(Some(LyricsDocument {
            provider: "custom".to_string(),
            format,
            lines: parsed.lines,
            offset_ms: parsed.offset_ms,
            matched_title: parsed.matched_title,
            matched_artist: parsed.matched_artist,
            duration_secs: parsed.duration_secs,
            language: parsed.language,
            attribution: Some(
                parsed
                    .attribution
                    .unwrap_or_else(|| cfg.display_name().to_string()),
            ),
        }));
    }

    if container.get("instrumental").and_then(Value::as_bool) == Some(true)
        && non_empty_str(
            container,
            &[
                "ttml",
                "syncedLyrics",
                "synced_lyrics",
                "lrc",
                "lyrics",
                "plainLyrics",
                "plain_lyrics",
                "plain",
            ],
        )
        .is_none()
    {
        return Ok(None);
    }

    let format_hint = non_empty_str(container, &["format"]);
    let mut doc: Option<LyricsDocument> = None;

    if let Some(ttml) = non_empty_str(container, &["ttml"]) {
        doc = Some(parse_ttml(ttml, "custom")?);
    } else if let Some(raw) = non_empty_str(
        container,
        &["syncedLyrics", "synced_lyrics", "lrc", "lyrics"],
    ) {
        if (format_hint.is_some_and(|f| f.eq_ignore_ascii_case("ttml")) || raw.starts_with('<'))
            && raw.contains("<tt")
        {
            doc = Some(parse_ttml(raw, "custom")?);
        }
        if doc.is_none() {
            doc = match parse_lrc(raw, "custom") {
                Ok(d) if !d.lines.is_empty() => Some(d),
                _ => parse_plain_lyrics(raw, "custom"),
            };
        }
    }

    if doc.is_none() {
        if let Some(plain) = non_empty_str(container, &["plainLyrics", "plain_lyrics", "plain"]) {
            doc = parse_plain_lyrics(plain, "custom");
        }
    }

    let Some(mut doc) = doc else {
        return Ok(None);
    };
    if doc.lines.is_empty() {
        return Ok(None);
    }

    if let Some(trans_lrc) = non_empty_str(
        container,
        &[
            "tlyric",
            "translatedLyrics",
            "translation_lrc",
            "translation",
        ],
    ) {
        merge_translation_lrc(&mut doc, trans_lrc);
    }
    if let Some(roman_lrc) = non_empty_str(
        container,
        &["romalrc", "romanizedLyrics", "roman_lrc", "roman"],
    ) {
        merge_roman_lrc(&mut doc, roman_lrc);
    }

    if let Some(off) = container
        .get("offset_ms")
        .or_else(|| container.get("offsetMs"))
        .or_else(|| container.get("offset"))
        .and_then(Value::as_i64)
    {
        doc.offset_ms = off;
    }
    if let Some(lang) = non_empty_str(container, &["language", "lang"]) {
        doc.language = Some(lang.to_string());
    }
    if let Some(t) = non_empty_str(container, &["trackName", "track_name", "title", "song"]) {
        doc.matched_title = Some(t.to_string());
    }
    if let Some(a) = non_empty_str(container, &["artistName", "artist_name", "artist"]) {
        doc.matched_artist = Some(a.to_string());
    }
    if let Some(dur) = parse_duration_field(container) {
        doc.duration_secs = Some(dur);
    }
    doc.provider = "custom".to_string();
    if doc.attribution.is_none() {
        doc.attribution = Some(cfg.display_name().to_string());
    }
    Ok(Some(doc))
}

/// Parses a custom provider HTTP body (`.lrc`, Enhanced LRC, TTML, plain text, or JSON).
pub fn parse_custom_payload(
    body: &str,
    cfg: &CustomLrcConfig,
    query: &TrackQuery,
) -> Result<Option<LyricsDocument>, LyricsError> {
    let trimmed = body.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() || looks_like_html(trimmed) {
        return Ok(None);
    }

    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        if let Ok(root) = serde_json::from_str::<Value>(trimmed) {
            if let Some(items) = root.as_array() {
                let mut best_scored: Option<(f64, &Value)> = None;
                let mut first_unscored: Option<&Value> = None;

                for item in items {
                    if !item.is_object() {
                        continue;
                    }
                    let has_synced = non_empty_str(
                        item,
                        &["ttml", "syncedLyrics", "synced_lyrics", "lrc", "lyrics"],
                    )
                    .is_some()
                        || item.get("lines").is_some_and(Value::is_array);
                    let has_plain =
                        non_empty_str(item, &["plainLyrics", "plain_lyrics", "plain"]).is_some();
                    if !has_synced && !has_plain {
                        continue;
                    }

                    let title = non_empty_str(item, &["trackName", "track_name", "title", "song"]);
                    let artist = non_empty_str(item, &["artistName", "artist_name", "artist"]);
                    if let (Some(t), Some(a)) = (title, artist) {
                        let cand = MatchCandidate {
                            title: t,
                            artist: a,
                            duration_secs: parse_duration_field(item),
                            has_synced,
                        };
                        let score = score_candidate(query, &cand);
                        if score.accepted && best_scored.is_none_or(|(best, _)| score.total > best)
                        {
                            best_scored = Some((score.total, item));
                        }
                    } else if first_unscored.is_none() {
                        first_unscored = Some(item);
                    }
                }

                if let Some((_, chosen)) = best_scored {
                    return parse_json_object_record(chosen, cfg);
                }
                if let Some(chosen) = first_unscored {
                    return parse_json_object_record(chosen, cfg);
                }
                return Ok(None);
            }

            return parse_json_object_record(&root, cfg);
        } else if trimmed.starts_with('{') {
            warn!("custom lyrics response looked like JSON object but failed to parse");
            return Ok(None);
        }
    }

    let mut doc = if trimmed.starts_with('<') && trimmed.contains("<tt") {
        parse_ttml(trimmed, "custom")?
    } else {
        match parse_lrc(trimmed, "custom") {
            Ok(parsed) if !parsed.lines.is_empty() => parsed,
            _ => match parse_plain_lyrics(trimmed, "custom") {
                Some(plain) => plain,
                None => return Ok(None),
            },
        }
    };

    doc.provider = "custom".to_string();
    doc.attribution = Some(cfg.display_name().to_string());
    Ok(Some(doc))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    type RecordedCall = (String, Vec<(String, String)>);

    struct RecordingMockHttp {
        responses: Mutex<VecDeque<Result<(u16, String), LyricsError>>>,
        calls: Mutex<Vec<RecordedCall>>,
    }

    impl RecordingMockHttp {
        fn new(items: Vec<Result<(u16, String), LyricsError>>) -> Self {
            Self {
                responses: Mutex::new(VecDeque::from(items)),
                calls: Mutex::new(Vec::new()),
            }
        }
    }

    impl LyricsHttpClient for RecordingMockHttp {
        fn get_text(
            &self,
            url: &str,
            headers: &[(&str, &str)],
        ) -> Result<(u16, String), LyricsError> {
            let owned_headers = headers
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect();
            self.calls
                .lock()
                .expect("lock calls")
                .push((url.to_string(), owned_headers));
            self.responses
                .lock()
                .expect("lock responses")
                .pop_front()
                .expect("unexpected HTTP call in custom mock")
        }

        fn post_text(
            &self,
            _url: &str,
            _headers: &[(&str, &str)],
            _body: &str,
        ) -> Result<(u16, String), LyricsError> {
            Err(LyricsError::Http("POST unused".to_string()))
        }
    }

    #[test]
    fn unconfigured_provider_makes_zero_http_requests() {
        let mock = RecordingMockHttp::new(Vec::new());
        let provider = CustomLrcProvider::new(mock, CustomLrcConfig::default())
            .with_min_interval(Duration::ZERO);
        let query = TrackQuery {
            title: "夜に駆ける".to_string(),
            artist: "YOASOBI".to_string(),
            album: None,
            duration_secs: Some(261),
            track_id: Some("x8VYWazR5mE".to_string()),
        };

        let res = provider.fetch(&query).expect("unconfigured fetch");
        assert_eq!(res, None);
        assert!(provider.client.calls.lock().expect("calls").is_empty());
    }

    #[test]
    fn expands_url_template_forwards_headers_and_parses_lrc_response() {
        let mock = RecordingMockHttp::new(vec![Ok((
            200,
            "[00:12.50]沈むように溶けてゆくように\n[00:17.00]<00:17.00>二人<00:17.80>だけの空が広がる夜に\n"
                .to_string(),
        ))]);
        let headers = CustomLrcConfig::parse_headers_input(
            "Authorization: Bearer test-token\nX-Custom-Source: self-hosted\n",
        );
        let cfg = CustomLrcConfig {
            name: "My LRC Server".to_string(),
            url_template:
                "https://lyrics.example.com/api/lrc?title={title}&artist={artist}&duration={duration}"
                    .to_string(),
            headers,
        };
        let provider = CustomLrcProvider::new(mock, cfg).with_min_interval(Duration::ZERO);
        let query = TrackQuery {
            title: "Yoru ni Kakeru".to_string(),
            artist: "YOASOBI".to_string(),
            album: Some("THE BOOK".to_string()),
            duration_secs: Some(261),
            track_id: None,
        };

        let doc = provider
            .fetch(&query)
            .expect("fetch succeeds")
            .expect("lrc document");
        assert_eq!(doc.provider, "custom");
        assert_eq!(doc.attribution.as_deref(), Some("My LRC Server"));
        assert_eq!(doc.format, LyricFormat::WordSynced);
        assert_eq!(doc.lines.len(), 2);

        let recorded = provider.client.calls.lock().expect("calls");
        assert_eq!(recorded.len(), 1);
        assert_eq!(
            recorded[0].0,
            "https://lyrics.example.com/api/lrc?title=Yoru%20ni%20Kakeru&artist=YOASOBI&duration=261"
        );
        assert!(recorded[0]
            .1
            .contains(&("Authorization".to_string(), "Bearer test-token".to_string())));
        assert!(recorded[0]
            .1
            .contains(&("X-Custom-Source".to_string(), "self-hosted".to_string())));
    }

    #[test]
    fn parses_normalized_json_with_translation_and_structured_lines_json() {
        let json_lrc = r#"{
            "data": {
                "title": "アイドル",
                "artist": "YOASOBI",
                "language": "ja",
                "offset_ms": 120,
                "syncedLyrics": "[00:05.00]無敵の笑顔で荒らすメディア\n[00:09.00]知りたいその秘密ミステリアス",
                "tlyric": "[00:05.00]Nụ cười bất khả chiến bại khuấy đảo truyền thông",
                "romalrc": "[00:05.00]muteki no egao de arasu media"
            }
        }"#;
        let cfg = CustomLrcConfig {
            name: "JSON Bridge".to_string(),
            url_template: "https://lyrics.example.com/get?t={title}".to_string(),
            headers: BTreeMap::new(),
        };
        let query = TrackQuery {
            title: "アイドル".to_string(),
            artist: "YOASOBI".to_string(),
            album: None,
            duration_secs: Some(213),
            track_id: None,
        };

        let doc = parse_custom_payload(json_lrc, &cfg, &query)
            .expect("parse json lrc")
            .expect("doc present");
        assert_eq!(doc.provider, "custom");
        assert_eq!(doc.format, LyricFormat::LineSynced);
        assert_eq!(doc.offset_ms, 120);
        assert_eq!(doc.language.as_deref(), Some("ja"));
        assert_eq!(
            doc.lines[0].translation.as_deref(),
            Some("Nụ cười bất khả chiến bại khuấy đảo truyền thông")
        );
        assert_eq!(
            doc.lines[0].roman.as_deref(),
            Some("muteki no egao de arasu media")
        );

        let structured = r#"{
            "lines": [
                {
                    "start_ms": 1000,
                    "end_ms": 3500,
                    "text": "夜に駆ける",
                    "words": [],
                    "roman": "yoru ni kakeru",
                    "translation": "Chạy vào màn đêm"
                }
            ]
        }"#;
        let doc2 = parse_custom_payload(structured, &cfg, &query)
            .expect("parse structured json")
            .expect("doc2 present");
        assert_eq!(doc2.format, LyricFormat::LineSynced);
        assert_eq!(doc2.lines.len(), 1);
        assert_eq!(doc2.lines[0].roman.as_deref(), Some("yoru ni kakeru"));
    }

    #[test]
    fn stops_on_http_429_and_ignores_html_soft_404() {
        let cfg = CustomLrcConfig {
            name: "Custom".to_string(),
            url_template: "https://lyrics.example.com/{title}".to_string(),
            headers: BTreeMap::new(),
        };
        let query = TrackQuery {
            title: "Song".to_string(),
            artist: "Artist".to_string(),
            album: None,
            duration_secs: Some(180),
            track_id: None,
        };
        assert_eq!(
            parse_custom_payload("<!DOCTYPE html><html><body>404</body></html>", &cfg, &query)
                .expect("html check"),
            None
        );

        let mock = RecordingMockHttp::new(vec![Ok((429, "Rate limit".to_string()))]);
        let provider = CustomLrcProvider::new(mock, cfg).with_min_interval(Duration::ZERO);
        let err = provider.fetch(&query).expect_err("must stop on 429");
        assert!(matches!(err, LyricsError::RateLimited));
    }
}
