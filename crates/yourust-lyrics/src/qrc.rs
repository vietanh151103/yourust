//! QQ Music QRC word-synchronized lyrics parser.

use crate::model::{LyricFormat, LyricLine, LyricWord, LyricsDocument, LyricsError};
use crate::util::{parse_ms_pair_prefix, try_apply_bracket_metadata};
use roxmltree::Document;

/// Parses QQ Music QRC content (either raw QRC lines or `<QrcInfos><Lyric_1 LyricContent="..."/>`).
pub fn parse_qrc(raw: &str, provider: &str) -> Result<LyricsDocument, LyricsError> {
    let cleaned = raw.strip_prefix('\u{feff}').unwrap_or(raw).trim();
    if cleaned.is_empty() {
        return Err(LyricsError::Parse("empty QRC input".to_string()));
    }

    let content = extract_qrc_lyric_content(cleaned)?;
    let mut matched_title: Option<String> = None;
    let mut matched_artist: Option<String> = None;
    let mut offset_ms: i64 = 0;

    let mut lines: Vec<LyricLine> = Vec::new();
    let mut has_word_sync = false;

    for raw_line in content.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }

        if let Some((start_ms, dur_ms, body)) = parse_ms_pair_prefix(trimmed) {
            let (text, words) = parse_qrc_words(body);
            if text.is_empty() {
                continue;
            }
            if !words.is_empty() {
                has_word_sync = true;
            }
            lines.push(LyricLine {
                start_ms,
                end_ms: Some(start_ms.saturating_add(dur_ms)),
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
            "QRC document contained no timed lyric lines".to_string(),
        ));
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

fn extract_qrc_lyric_content(input: &str) -> Result<String, LyricsError> {
    if !input.contains("LyricContent") {
        return Ok(input.to_string());
    }
    if let Ok(xml) = Document::parse(input) {
        for node in xml.descendants() {
            if let Some(content) = node.attribute("LyricContent") {
                return Ok(content.to_string());
            }
        }
    }

    // Fallback attribute extraction for malformed XML wrappers occasionally returned by QQ CDN.
    if let Some(pos) = input.find("LyricContent=\"") {
        let after = &input[pos + "LyricContent=\"".len()..];
        if let Some(end_quote) = after.find("\"") {
            return Ok(after[..end_quote]
                .replace("&quot;", "\"")
                .replace("&apos;", "'")
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&amp;", "&")
                .replace("&#10;", "\n")
                .replace("&#13;", "\r"));
        }
    }

    Err(LyricsError::Parse(
        "QRC XML wrapper missing LyricContent".to_string(),
    ))
}

fn parse_qrc_words(body: &str) -> (String, Vec<LyricWord>) {
    let mut words: Vec<LyricWord> = Vec::new();
    let mut full_text = String::new();
    let mut cursor = 0usize;

    while cursor < body.len() {
        let Some(rel_open) = body[cursor..].find('(') else {
            break;
        };
        let open_idx = cursor + rel_open;
        let Some(rel_close) = body[open_idx + 1..].find(')') else {
            break;
        };
        let close_idx = open_idx + 1 + rel_close;
        let inner = &body[open_idx + 1..close_idx];

        if let Some((w_start, w_dur)) = parse_two_u64(inner) {
            let word_slice = &body[cursor..open_idx];
            if !word_slice.is_empty() {
                words.push(LyricWord {
                    start_ms: w_start,
                    end_ms: w_start.saturating_add(w_dur),
                    text: word_slice.to_string(),
                    roman: None,
                });
                full_text.push_str(word_slice);
            }
            cursor = close_idx + 1;
        } else {
            // Keep non-timing parenthetical text as part of the next word.
            cursor = close_idx + 1;
        }
    }

    if words.is_empty() {
        (body.trim().to_string(), Vec::new())
    } else {
        if cursor < body.len() {
            let tail = body[cursor..].trim_end();
            if !tail.is_empty() {
                if let Some(last) = words.last_mut() {
                    last.text.push_str(tail);
                }
                full_text.push_str(tail);
            }
        }
        (full_text.trim().to_string(), words)
    }
}

fn parse_two_u64(inner: &str) -> Option<(u64, u64)> {
    let (a, b) = inner.split_once(',')?;
    let first: u64 = a.trim().parse().ok()?;
    let second: u64 = b.trim().parse().ok()?;
    Some((first, second))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_xml_wrapped_qrc_with_word_timings() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<QrcInfos>
  <LyricInfo>
    <Lyric_1 LyricType="1" LyricContent="[ti:Night Song]&#10;[ar:Tester]&#10;[offset:100]&#10;[1000,1200]Hello (1000,500)world(1500,700)&#10;[2500,900]你(2500,400)好(2900,500)"/>
  </LyricInfo>
</QrcInfos>"#;

        let doc = parse_qrc(xml, "qq_music").expect("parse XML QRC");
        assert_eq!(doc.format, LyricFormat::WordSynced);
        assert_eq!(doc.matched_title.as_deref(), Some("Night Song"));
        assert_eq!(doc.matched_artist.as_deref(), Some("Tester"));
        assert_eq!(doc.offset_ms, 100);
        assert_eq!(doc.lines.len(), 2);

        assert_eq!(doc.lines[0].text, "Hello world");
        assert_eq!(doc.lines[0].end_ms, Some(2_200));
        assert_eq!(doc.lines[0].words.len(), 2);
        assert_eq!(doc.lines[0].words[0].start_ms, 1_000);
        assert_eq!(doc.lines[0].words[0].end_ms, 1_500);
        assert_eq!(doc.lines[0].words[1].text, "world");

        assert_eq!(doc.lines[1].text, "你好");
        assert_eq!(doc.lines[1].words[0].text, "你");
        assert_eq!(doc.lines[1].words[1].text, "好");
    }
}
