//! Lyric translation & offline/online romanization extras.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use yourust_source::{DefaultHttpTransport, HttpTransport};

const GTX_TRANSLATE_URL: &str = "https://translate.googleapis.com/translate_a/single";
const MAX_CHUNK_CHARS: usize = 900;
const MAX_CHUNK_LINES: usize = 24;
const MAX_MEM_CACHE: usize = 48;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Extras {
    pub roman: Vec<Option<String>>,
    pub trans: Vec<Option<String>>,
}

pub fn non_latin(s: &str) -> bool {
    s.chars()
        .any(|c| c as u32 > 0x024F && !c.is_whitespace() && !c.is_ascii_punctuation())
}

fn mem_cache() -> &'static Mutex<HashMap<(String, String, String), Extras>> {
    static CACHE: OnceLock<Mutex<HashMap<(String, String, String), Extras>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn safe_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "none".to_owned()
    } else {
        out
    }
}

fn cache_file_path(
    cache_dir: &Path,
    video_id: &str,
    source: &str,
    target: &str,
) -> std::path::PathBuf {
    cache_dir.join(format!(
        "{}_{}_{}.json",
        safe_component(video_id),
        safe_component(source),
        safe_component(target)
    ))
}

fn extras_has_content(extras: &Extras) -> bool {
    extras.trans.iter().any(Option::is_some) || extras.roman.iter().any(Option::is_some)
}

fn same_text(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

fn url_encode_component(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// Parses Google Translate `client=gtx&dt=t&dt=rm` JSON into `(translated_text, source_romanization)`.
pub fn parse_gtx_response(bytes: &[u8]) -> Result<(String, Option<String>), String> {
    let root: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|e| format!("translate json: {e}"))?;
    let Some(segments) = root.get(0).and_then(|v| v.as_array()) else {
        return Err("translate json missing segment array".to_owned());
    };

    let mut translated = String::new();
    let mut roman = String::new();

    for seg in segments {
        let Some(arr) = seg.as_array() else {
            continue;
        };
        if let Some(t) = arr.first().and_then(|v| v.as_str()) {
            translated.push_str(t);
        }
        if let Some(rm) = arr.get(3).and_then(|v| v.as_str()) {
            let trimmed = rm.trim();
            if !trimmed.is_empty() {
                if !roman.is_empty() {
                    roman.push('\n');
                }
                roman.push_str(trimmed);
            }
        }
    }

    let roman_opt = (!roman.is_empty()).then_some(roman);
    Ok((translated, roman_opt))
}

enum TranslateStep {
    Ok(String, Option<String>),
    RateLimited,
    Failed(String),
}

fn request_gtx<T: HttpTransport>(transport: &T, query: &str, target: &str) -> TranslateStep {
    let url = format!(
        "{GTX_TRANSLATE_URL}?client=gtx&sl=auto&tl={}&dt=t&dt=rm&q={}",
        url_encode_component(target),
        url_encode_component(query),
    );
    let headers = [
        ("User-Agent", "Mozilla/5.0"),
        ("Accept", "application/json"),
    ];
    match transport.get_bytes(&url, &headers) {
        Ok(resp) => {
            if resp.status == 429 || resp.status == 403 {
                return TranslateStep::RateLimited;
            }
            if !(200..300).contains(&resp.status) {
                return TranslateStep::Failed(format!("HTTP {}", resp.status));
            }
            match parse_gtx_response(&resp.bytes) {
                Ok((tr, rm)) => TranslateStep::Ok(tr, rm),
                Err(e) => TranslateStep::Failed(e),
            }
        }
        Err(e) => TranslateStep::Failed(e.to_string()),
    }
}

fn normalize_single_line(s: &str) -> String {
    s.split(['\r', '\n'])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn split_lines_exact(raw: &str, expected: usize) -> Option<Vec<String>> {
    let trimmed = raw.trim_end_matches(['\r', '\n']);
    let parts: Vec<String> = trimmed.split('\n').map(|s| s.trim().to_owned()).collect();
    (parts.len() == expected).then_some(parts)
}

/// Computes offline romanization (`yourust_translit`) and translated lyrics via `transport`.
pub fn fetch_extras_with<T: HttpTransport>(
    transport: &T,
    lines: &[String],
    lang: Option<&str>,
    target: &str,
) -> Extras {
    let mut extras = Extras {
        roman: vec![None; lines.len()],
        trans: vec![None; lines.len()],
    };
    if lines.is_empty() {
        return extras;
    }

    let non_empty_refs: Vec<&str> = lines
        .iter()
        .map(|s| s.as_str())
        .filter(|s| !s.trim().is_empty())
        .collect();
    if non_empty_refs.is_empty() {
        return extras;
    }

    let is_japanese = lang.is_some_and(yourust_translit::is_japanese_tag)
        || yourust_translit::looks_like_japanese_lyrics(&non_empty_refs);
    let is_cantonese = !is_japanese
        && (lang.is_some_and(yourust_translit::is_cantonese_tag)
            || yourust_translit::looks_like_cantonese_lyrics(&non_empty_refs));

    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let rom = if is_japanese
            && yourust_translit::detect_script(trimmed) == yourust_translit::ScriptKind::Chinese
        {
            let converted = yourust_translit::transliterate_japanese_line(trimmed);
            (!converted.is_empty() && converted != trimmed).then_some(converted)
        } else {
            yourust_translit::transliterate_line(trimmed, is_cantonese)
        };
        if let Some(rom) = rom {
            extras.roman[idx] = Some(rom);
        }
    }

    let clean_target = target.trim();
    if clean_target.is_empty() {
        return extras;
    }

    let items: Vec<(usize, String)> = lines
        .iter()
        .enumerate()
        .filter_map(|(i, s)| {
            let norm = normalize_single_line(s);
            (!norm.is_empty()).then_some((i, norm))
        })
        .collect();

    let mut pos = 0usize;
    while pos < items.len() {
        let mut end = pos;
        let mut char_sum = 0usize;
        while end < items.len() && (end - pos) < MAX_CHUNK_LINES {
            let add_len = items[end].1.len() + usize::from(end > pos);
            if end > pos && char_sum + add_len > MAX_CHUNK_CHARS {
                break;
            }
            char_sum += add_len;
            end += 1;
        }

        let chunk = &items[pos..end];
        let joined = chunk
            .iter()
            .map(|(_, text)| text.as_str())
            .collect::<Vec<_>>()
            .join("\n");

        match request_gtx(transport, &joined, clean_target) {
            TranslateStep::RateLimited => {
                log::warn!("lyric translation rate limited; stopping requests");
                break;
            }
            TranslateStep::Failed(err) => {
                log::debug!("lyric batch translation failed: {err}");
            }
            TranslateStep::Ok(tr_text, rm_text) => {
                if let Some(parts) = split_lines_exact(&tr_text, chunk.len()) {
                    for ((orig_idx, orig_line), tr_line) in chunk.iter().zip(parts) {
                        if !tr_line.is_empty() && !same_text(&tr_line, orig_line) {
                            extras.trans[*orig_idx] = Some(tr_line);
                        }
                    }
                    if let Some(rm_parts) = rm_text
                        .as_deref()
                        .and_then(|r| split_lines_exact(r, chunk.len()))
                    {
                        for ((orig_idx, orig_line), rm_line) in chunk.iter().zip(rm_parts) {
                            if extras.roman[*orig_idx].is_none()
                                && non_latin(orig_line)
                                && !rm_line.is_empty()
                                && !same_text(&rm_line, orig_line)
                            {
                                extras.roman[*orig_idx] = Some(rm_line);
                            }
                        }
                    }
                } else {
                    // Fallback per line when the translation engine collapsed newlines.
                    let mut rate_limited = false;
                    for (orig_idx, orig_line) in chunk {
                        match request_gtx(transport, orig_line, clean_target) {
                            TranslateStep::RateLimited => {
                                log::warn!("lyric translation rate limited; stopping requests");
                                rate_limited = true;
                                break;
                            }
                            TranslateStep::Failed(err) => {
                                log::debug!("single-line lyric translation failed: {err}");
                            }
                            TranslateStep::Ok(single_tr, single_rm) => {
                                let clean_tr = normalize_single_line(&single_tr);
                                if !clean_tr.is_empty() && !same_text(&clean_tr, orig_line) {
                                    extras.trans[*orig_idx] = Some(clean_tr);
                                }
                                if extras.roman[*orig_idx].is_none() && non_latin(orig_line) {
                                    if let Some(rm) = single_rm {
                                        let clean_rm = normalize_single_line(&rm);
                                        if !clean_rm.is_empty() && !same_text(&clean_rm, orig_line)
                                        {
                                            extras.roman[*orig_idx] = Some(clean_rm);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if rate_limited {
                        break;
                    }
                }
            }
        }

        pos = end;
    }

    extras
}

/// Returns cached or freshly fetched translation/romanization extras for a song's lyrics.
pub fn fetch_extras(
    cache_dir: &Path,
    video_id: &str,
    source: &str,
    lines: &[String],
    lang: Option<&str>,
    target: &str,
) -> Extras {
    let key = (video_id.to_owned(), source.to_owned(), target.to_owned());
    if let Ok(guard) = mem_cache().lock()
        && let Some(hit) = guard.get(&key)
        && hit.roman.len() == lines.len()
        && hit.trans.len() == lines.len()
    {
        return hit.clone();
    }

    let disk_path = cache_file_path(cache_dir, video_id, source, target);
    if let Ok(bytes) = std::fs::read(&disk_path)
        && let Ok(hit) = serde_json::from_slice::<Extras>(&bytes)
        && hit.roman.len() == lines.len()
        && hit.trans.len() == lines.len()
    {
        if let Ok(mut guard) = mem_cache().lock() {
            if guard.len() >= MAX_MEM_CACHE {
                guard.clear();
            }
            guard.insert(key, hit.clone());
        }
        return hit;
    }

    let transport = DefaultHttpTransport::new();
    let extras = fetch_extras_with(&transport, lines, lang, target);

    if extras_has_content(&extras) {
        if let Ok(mut guard) = mem_cache().lock() {
            if guard.len() >= MAX_MEM_CACHE {
                guard.clear();
            }
            guard.insert(key, extras.clone());
        }
        if std::fs::create_dir_all(cache_dir).is_ok()
            && let Ok(json) = serde_json::to_vec(&extras)
        {
            let _ = std::fs::write(&disk_path, json);
        }
    }

    extras
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use yourust_source::{HttpBytesResponse, HttpResponse, SourceError};

    struct QueueMockHttp {
        responses: Mutex<VecDeque<Result<HttpBytesResponse, SourceError>>>,
        urls: Mutex<Vec<String>>,
    }

    impl QueueMockHttp {
        fn new(items: Vec<Result<HttpBytesResponse, SourceError>>) -> Self {
            Self {
                responses: Mutex::new(VecDeque::from(items)),
                urls: Mutex::new(Vec::new()),
            }
        }
    }

    impl HttpTransport for QueueMockHttp {
        fn post_json(
            &self,
            _url: &str,
            _headers: &[(&str, &str)],
            _body: &str,
        ) -> Result<HttpResponse, SourceError> {
            Err(SourceError::Http("unused".into()))
        }

        fn get_bytes(
            &self,
            url: &str,
            _headers: &[(&str, &str)],
        ) -> Result<HttpBytesResponse, SourceError> {
            self.urls.lock().unwrap().push(url.to_owned());
            self.responses
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Err(SourceError::Http("no more mock responses".into())))
        }
    }

    #[test]
    fn parses_gtx_response_translation_and_romanization() {
        let payload = br#"[
            [
                ["Xin chao\n","Hello\n",null,null,10],
                ["The gioi","World",null,null,10],
                [null,null,null,"Annyeong\nSesang"]
            ],
            null,
            "en"
        ]"#;
        let (tr, rm) = parse_gtx_response(payload).expect("parse gtx");
        assert_eq!(tr, "Xin chao\nThe gioi");
        assert_eq!(rm.as_deref(), Some("Annyeong\nSesang"));
    }

    #[test]
    fn fetch_extras_translates_batched_lines_and_keeps_instrumental_slots_aligned() {
        let payload = br#"[
            [
                ["Cau mot\n","First line\n",null,null,10],
                ["Cau hai","Second line",null,null,10]
            ],
            null,
            "en"
        ]"#;
        let mock = QueueMockHttp::new(vec![Ok(HttpBytesResponse {
            status: 200,
            bytes: payload.to_vec(),
        })]);
        let lines = vec![
            String::new(),
            "First line".to_owned(),
            "   ".to_owned(),
            "Second line".to_owned(),
        ];
        let extras = fetch_extras_with(&mock, &lines, None, "vi");
        assert_eq!(
            extras.trans,
            vec![
                None,
                Some("Cau mot".to_owned()),
                None,
                Some("Cau hai".to_owned()),
            ]
        );
        assert_eq!(mock.urls.lock().unwrap().len(), 1);
    }

    #[test]
    fn fetch_extras_falls_back_per_line_when_batch_newline_count_mismatches() {
        let bad_batch = br#"[
            [["Cau mot hai","Line 1\nLine 2",null,null,10]],
            null,
            "en"
        ]"#;
        let line1 = br#"[ [["Cau mot","Line 1",null,null,10]], null, "en" ]"#;
        let line2 = br#"[ [["Cau hai","Line 2",null,null,10]], null, "en" ]"#;
        let mock = QueueMockHttp::new(vec![
            Ok(HttpBytesResponse {
                status: 200,
                bytes: bad_batch.to_vec(),
            }),
            Ok(HttpBytesResponse {
                status: 200,
                bytes: line1.to_vec(),
            }),
            Ok(HttpBytesResponse {
                status: 200,
                bytes: line2.to_vec(),
            }),
        ]);
        let lines = vec!["Line 1".to_owned(), "Line 2".to_owned()];
        let extras = fetch_extras_with(&mock, &lines, None, "vi");
        assert_eq!(
            extras.trans,
            vec![Some("Cau mot".to_owned()), Some("Cau hai".to_owned())]
        );
        assert_eq!(mock.urls.lock().unwrap().len(), 3);
    }

    #[test]
    fn fetch_extras_fills_offline_korean_romanization_and_stops_on_http_429() {
        let mut lines = Vec::new();
        for _ in 0..30 {
            lines.push("사랑해요".to_owned());
        }
        let mock = QueueMockHttp::new(vec![
            Ok(HttpBytesResponse {
                status: 429,
                bytes: Vec::new(),
            }),
            Ok(HttpBytesResponse {
                status: 200,
                bytes: br#"[ [["never","never",null,null,10]] ]"#.to_vec(),
            }),
        ]);
        let extras = fetch_extras_with(&mock, &lines, None, "vi");
        assert_eq!(mock.urls.lock().unwrap().len(), 1);
        assert!(
            extras
                .roman
                .iter()
                .all(|r| r.as_deref() == Some("saranghaeyo"))
        );
        assert!(extras.trans.iter().all(Option::is_none));
    }
}
