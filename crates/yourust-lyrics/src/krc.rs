//! Kugou Music KRC binary decoder (`krc1` + XOR + zlib) and word-synced parser.

use crate::model::{LyricFormat, LyricLine, LyricWord, LyricsDocument, LyricsError};
use crate::util::{decode_base64, parse_ms_pair_prefix, try_apply_bracket_metadata};
use miniz_oxide::inflate::decompress_to_vec_zlib;
use serde::Deserialize;

const KRC_XOR_KEY: [u8; 16] = [
    64, 71, 97, 119, 94, 50, 116, 71, 81, 54, 49, 45, 206, 210, 110, 105,
];

#[derive(Debug, Deserialize)]
struct KrcLanguagePayload {
    #[serde(default)]
    content: Vec<KrcLanguageEntry>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct KrcLanguageEntry {
    #[serde(default)]
    r#type: i32,
    #[serde(default)]
    lyric_content: Vec<Vec<String>>,
}

/// Decodes a binary Kugou `.krc` payload (`krc1` magic + 16-byte XOR + zlib) to UTF-8 text.
pub fn decode_krc_bytes(raw: &[u8]) -> Result<String, LyricsError> {
    if raw.len() <= 4 || &raw[..4] != b"krc1" {
        return Err(LyricsError::Parse(
            "missing krc1 magic header in Kugou KRC payload".to_string(),
        ));
    }

    let xored: Vec<u8> = raw[4..]
        .iter()
        .enumerate()
        .map(|(i, &b)| b ^ KRC_XOR_KEY[i % KRC_XOR_KEY.len()])
        .collect();

    let decompressed = decompress_to_vec_zlib(&xored)
        .map_err(|err| LyricsError::Parse(format!("failed to inflate KRC zlib stream: {err:?}")))?;

    let text = String::from_utf8(decompressed)
        .map_err(|err| LyricsError::Parse(format!("decoded KRC is not valid UTF-8: {err}")))?;
    Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_string())
}

/// Decodes and parses a binary Kugou KRC buffer into a [`LyricsDocument`].
pub fn parse_krc_bytes(raw: &[u8], provider: &str) -> Result<LyricsDocument, LyricsError> {
    let text = decode_krc_bytes(raw)?;
    parse_krc_text(&text, provider)
}

/// Parses decrypted UTF-8 Kugou KRC text (including optional `[language:<base64>]` translations).
pub fn parse_krc_text(raw: &str, provider: &str) -> Result<LyricsDocument, LyricsError> {
    let cleaned = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let mut matched_title: Option<String> = None;
    let mut matched_artist: Option<String> = None;
    let mut offset_ms: i64 = 0;

    let mut translations_by_line: Vec<Vec<String>> = Vec::new();
    let mut romans_by_line: Vec<Vec<String>> = Vec::new();
    let mut lines: Vec<LyricLine> = Vec::new();
    let mut has_word_sync = false;

    for raw_line in cleaned.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }

        if let Some(b64_lang) = trimmed
            .strip_prefix("[language:")
            .and_then(|s| s.strip_suffix(']'))
        {
            if let Ok(decoded_bytes) = decode_base64(b64_lang.trim()) {
                if let Ok(lang_json) = serde_json::from_slice::<KrcLanguagePayload>(&decoded_bytes)
                {
                    for entry in lang_json.content {
                        match entry.r#type {
                            1 => translations_by_line = entry.lyric_content,
                            0 => romans_by_line = entry.lyric_content,
                            _ => {}
                        }
                    }
                }
            }
            continue;
        }

        if let Some((line_start_ms, line_dur_ms, body)) = parse_ms_pair_prefix(trimmed) {
            let (text, words) = parse_krc_words(line_start_ms, body);
            if text.is_empty() {
                continue;
            }
            if !words.is_empty() {
                has_word_sync = true;
            }
            lines.push(LyricLine {
                start_ms: line_start_ms,
                end_ms: Some(line_start_ms.saturating_add(line_dur_ms)),
                text,
                words,
                roman: None,
                translation: None,
            });
            continue;
        }

        let _ = try_apply_bracket_metadata(
            trimmed,
            &mut matched_title,
            &mut matched_artist,
            &mut offset_ms,
        );
    }

    if lines.is_empty() {
        return Err(LyricsError::Parse(
            "KRC document contained no timed lyric lines".to_string(),
        ));
    }

    for (idx, line) in lines.iter_mut().enumerate() {
        if let Some(tr_parts) = translations_by_line.get(idx) {
            let joined = tr_parts.join("").trim().to_string();
            if !joined.is_empty() && joined != "//" {
                line.translation = Some(joined);
            }
        }
        if let Some(rom_parts) = romans_by_line.get(idx) {
            let non_empty: Vec<String> = rom_parts
                .iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if !non_empty.is_empty() {
                line.roman = Some(non_empty.join(" "));
                if rom_parts.len() == line.words.len() {
                    for (word, rom) in line.words.iter_mut().zip(rom_parts.iter()) {
                        let clean_rom = rom.trim();
                        if !clean_rom.is_empty() {
                            word.roman = Some(clean_rom.to_string());
                        }
                    }
                }
            }
        }
    }

    lines.sort_by_key(|line| line.start_ms);

    Ok(LyricsDocument {
        provider: provider.to_string(),
        format: if has_word_sync {
            LyricFormat::WordSynced
        } else {
            LyricFormat::LineSynced
        },
        lines,
        offset_ms,
        matched_title,
        matched_artist,
        duration_secs: None,
        language: None,
        attribution: None,
    })
}

fn parse_krc_words(line_start_ms: u64, body: &str) -> (String, Vec<LyricWord>) {
    let mut words: Vec<LyricWord> = Vec::new();
    let mut full_text = String::new();
    let mut cursor = 0usize;
    let mut pending: Option<(u64, u64)> = None;

    while let Some(rel_open) = body[cursor..].find('<') {
        let open_idx = cursor + rel_open;
        let between = &body[cursor..open_idx];
        if let Some((rel_ms, dur_ms)) = pending {
            if !between.is_empty() {
                let w_start = line_start_ms.saturating_add(rel_ms);
                words.push(LyricWord {
                    start_ms: w_start,
                    end_ms: w_start.saturating_add(dur_ms),
                    text: between.to_string(),
                    roman: None,
                });
                full_text.push_str(between);
            }
        } else if !between.is_empty() {
            full_text.push_str(between);
        }

        let Some(rel_close) = body[open_idx + 1..].find('>') else {
            cursor = open_idx;
            break;
        };
        let close_idx = open_idx + 1 + rel_close;
        let tag_inner = &body[open_idx + 1..close_idx];
        if let Some((rel_ms, dur_ms)) = parse_krc_word_tag(tag_inner) {
            pending = Some((rel_ms, dur_ms));
            cursor = close_idx + 1;
        } else {
            let literal = &body[open_idx..=close_idx];
            full_text.push_str(literal);
            cursor = close_idx + 1;
        }
    }

    let tail = &body[cursor..];
    if let Some((rel_ms, dur_ms)) = pending {
        if !tail.is_empty() {
            let w_start = line_start_ms.saturating_add(rel_ms);
            words.push(LyricWord {
                start_ms: w_start,
                end_ms: w_start.saturating_add(dur_ms),
                text: tail.to_string(),
                roman: None,
            });
            full_text.push_str(tail);
        }
    } else if words.is_empty() {
        return (body.trim().to_string(), Vec::new());
    }

    (full_text.trim().to_string(), words)
}

fn parse_krc_word_tag(tag_inner: &str) -> Option<(u64, u64)> {
    let mut parts = tag_inner.split(',');
    let rel_ms: u64 = parts.next()?.trim().parse().ok()?;
    let dur_ms: u64 = parts.next()?.trim().parse().ok()?;
    // Allow optional 3rd numeric hash field (`<rel,dur,0>`).
    if let Some(third) = parts.next() {
        let _: u64 = third.trim().parse().ok()?;
    }
    if parts.next().is_some() {
        return None;
    }
    Some((rel_ms, dur_ms))
}

#[cfg(test)]
mod tests {
    use super::*;
    use miniz_oxide::deflate::compress_to_vec_zlib;

    fn encode_test_base64(bytes: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let b0 = chunk[0];
            let b1 = *chunk.get(1).unwrap_or(&0);
            let b2 = *chunk.get(2).unwrap_or(&0);
            out.push(char::from(TABLE[(b0 >> 2) as usize]));
            out.push(char::from(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize]));
            out.push(if chunk.len() > 1 {
                char::from(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize])
            } else {
                '='
            });
            out.push(if chunk.len() > 2 {
                char::from(TABLE[(b2 & 0x3f) as usize])
            } else {
                '='
            });
        }
        out
    }

    #[test]
    fn decodes_binary_krc1_with_embedded_translations_and_word_timings() {
        let lang_json = r#"{"content":[{"type":0,"lyricContent":[["an ","nyeong"]]},{"type":1,"lyricContent":[["Xin chào"]]}]}"#;
        let lang_b64 = encode_test_base64(lang_json.as_bytes());
        let plain_krc = format!(
            "[ti:Kugou Song]\n[ar:Singer]\n[offset:-50]\n[language:{lang_b64}]\n[5000,1400]<0,400,0>안<400,800,0>녕\n"
        );

        let compressed = compress_to_vec_zlib(plain_krc.as_bytes(), 6);
        let mut krc_bytes = b"krc1".to_vec();
        for (i, b) in compressed.into_iter().enumerate() {
            krc_bytes.push(b ^ KRC_XOR_KEY[i % KRC_XOR_KEY.len()]);
        }

        let doc = parse_krc_bytes(&krc_bytes, "kugou").expect("decode and parse KRC");
        assert_eq!(doc.format, LyricFormat::WordSynced);
        assert_eq!(doc.matched_title.as_deref(), Some("Kugou Song"));
        assert_eq!(doc.offset_ms, -50);
        assert_eq!(doc.lines.len(), 1);

        let line = &doc.lines[0];
        assert_eq!(line.start_ms, 5_000);
        assert_eq!(line.end_ms, Some(6_400));
        assert_eq!(line.text, "안녕");
        assert_eq!(line.translation.as_deref(), Some("Xin chào"));
        assert_eq!(line.roman.as_deref(), Some("an nyeong"));
        assert_eq!(line.words.len(), 2);
        assert_eq!(line.words[0].start_ms, 5_000);
        assert_eq!(line.words[0].end_ms, 5_400);
        assert_eq!(line.words[0].roman.as_deref(), Some("an"));
        assert_eq!(line.words[1].start_ms, 5_400);
        assert_eq!(line.words[1].end_ms, 6_200);
        assert_eq!(line.words[1].roman.as_deref(), Some("nyeong"));
    }
}
