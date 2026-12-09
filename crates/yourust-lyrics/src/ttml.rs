//! TTML (Timed Text Markup Language) XML parser supporting line- and word-level timings.

use crate::model::{LyricFormat, LyricLine, LyricWord, LyricsDocument, LyricsError};
use roxmltree::{Document, Node};

/// Parses TTML XML lyrics (line-synced `<p>` elements and word-synced `<span>` children).
pub fn parse_ttml(raw: &str, provider: &str) -> Result<LyricsDocument, LyricsError> {
    let cleaned = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let doc = Document::parse(cleaned)
        .map_err(|err| LyricsError::Parse(format!("invalid TTML XML: {err}")))?;

    let mut lines: Vec<LyricLine> = Vec::new();
    let mut has_word_sync = false;

    for node in doc.descendants() {
        if !node.is_element() || node.tag_name().name() != "p" {
            continue;
        }
        let Some(begin_str) = node.attribute("begin") else {
            continue;
        };
        let Some(start_ms) = parse_ttml_time_ms(begin_str) else {
            continue;
        };
        let end_ms = node
            .attribute("end")
            .and_then(parse_ttml_time_ms)
            .or_else(|| {
                node.attribute("dur")
                    .and_then(parse_ttml_time_ms)
                    .map(|dur| start_ms.saturating_add(dur))
            });

        let parsed = parse_p_children(node, end_ms);
        if parsed.text.is_empty() {
            continue;
        }
        if !parsed.words.is_empty() {
            has_word_sync = true;
        }

        lines.push(LyricLine {
            start_ms,
            end_ms,
            text: parsed.text,
            words: parsed.words,
            roman: parsed.roman,
            translation: parsed.translation,
        });
    }

    if lines.is_empty() {
        return Err(LyricsError::Parse(
            "TTML document contained no timed <p> lyric lines".to_string(),
        ));
    }

    lines.sort_by_key(|line| line.start_ms);

    // Fill missing line end_ms from subsequent line's start_ms.
    for idx in 0..lines.len() {
        if lines[idx].end_ms.is_none() {
            lines[idx].end_ms = lines.get(idx + 1).map(|next| next.start_ms);
        }
        if !lines[idx].words.is_empty() {
            let line_end = lines[idx].end_ms;
            let words = &mut lines[idx].words;
            for w_idx in 0..words.len() {
                if words[w_idx].end_ms <= words[w_idx].start_ms {
                    let fallback_end = words
                        .get(w_idx + 1)
                        .map(|n| n.start_ms)
                        .or(line_end)
                        .unwrap_or(words[w_idx].start_ms + 4_000);
                    words[w_idx].end_ms = fallback_end.max(words[w_idx].start_ms);
                }
            }
        }
    }

    Ok(LyricsDocument {
        provider: provider.to_string(),
        format: if has_word_sync {
            LyricFormat::WordSynced
        } else {
            LyricFormat::LineSynced
        },
        lines,
        offset_ms: 0,
        matched_title: None,
        matched_artist: None,
        duration_secs: None,
        language: None,
        attribution: None,
    })
}

struct ParsedParagraph {
    text: String,
    words: Vec<LyricWord>,
    roman: Option<String>,
    translation: Option<String>,
}

fn parse_p_children(p_node: Node<'_, '_>, line_end_ms: Option<u64>) -> ParsedParagraph {
    let mut text = String::new();
    let mut words: Vec<LyricWord> = Vec::new();
    let mut roman_parts: Vec<String> = Vec::new();
    let mut translation_parts: Vec<String> = Vec::new();
    let mut pending_space_after_word = false;

    for child in p_node.children() {
        if child.is_text() {
            if let Some(raw_txt) = child.text() {
                let normalized = normalize_xml_inline_text(raw_txt);
                if !normalized.is_empty() {
                    if normalized == " " && !words.is_empty() {
                        pending_space_after_word = true;
                    } else if normalized != " " {
                        pending_space_after_word = false;
                    }
                    push_normalized_segment(&mut text, &normalized);
                }
            }
            continue;
        }

        if !child.is_element() {
            continue;
        }
        let tag = child.tag_name().name();
        if tag == "br" {
            pending_space_after_word = false;
            if !text.ends_with(' ') && !text.is_empty() {
                text.push(' ');
            }
            continue;
        }
        if tag != "span" {
            pending_space_after_word = false;
            let nested = collect_plain_text(child);
            if !nested.is_empty() {
                push_normalized_segment(&mut text, &nested);
            }
            continue;
        }

        let role = attr_local(child, "role").unwrap_or("");
        match role {
            "x-translation" => {
                pending_space_after_word = false;
                let tr = collect_plain_text(child);
                if !tr.is_empty() {
                    translation_parts.push(tr);
                }
            }
            "x-roman" => {
                pending_space_after_word = false;
                let rm = collect_plain_text(child);
                if !rm.is_empty() {
                    roman_parts.push(rm);
                }
            }
            _ => {
                let span_text = collect_plain_text(child);
                if span_text.is_empty() {
                    continue;
                }
                if pending_space_after_word {
                    if let Some(last_word) = words.last_mut() {
                        if !last_word.text.ends_with(' ') {
                            last_word.text.push(' ');
                        }
                    }
                    pending_space_after_word = false;
                }
                if let Some(w_start) = child.attribute("begin").and_then(parse_ttml_time_ms) {
                    let w_end = child
                        .attribute("end")
                        .and_then(parse_ttml_time_ms)
                        .or_else(|| {
                            child
                                .attribute("dur")
                                .and_then(parse_ttml_time_ms)
                                .map(|d| w_start.saturating_add(d))
                        })
                        .or(line_end_ms)
                        .unwrap_or(w_start);
                    words.push(LyricWord {
                        start_ms: w_start,
                        end_ms: w_end.max(w_start),
                        text: span_text.clone(),
                        roman: None,
                    });
                }
                push_normalized_segment(&mut text, &span_text);
            }
        }
    }

    ParsedParagraph {
        text: text.trim().to_string(),
        words,
        roman: if roman_parts.is_empty() {
            None
        } else {
            Some(roman_parts.join(" "))
        },
        translation: if translation_parts.is_empty() {
            None
        } else {
            Some(translation_parts.join(" "))
        },
    }
}

fn attr_local<'a>(node: Node<'a, '_>, local_name: &str) -> Option<&'a str> {
    node.attributes()
        .find(|attr| attr.name() == local_name)
        .map(|attr| attr.value())
}

fn collect_plain_text(node: Node<'_, '_>) -> String {
    let mut out = String::new();
    for desc in node.descendants() {
        if desc.is_text() {
            if let Some(txt) = desc.text() {
                let norm = normalize_xml_inline_text(txt);
                push_normalized_segment(&mut out, &norm);
            }
        }
    }
    out.trim().to_string()
}

fn normalize_xml_inline_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut last_space = false;
    for ch in raw.chars() {
        if ch.is_whitespace() {
            if !last_space {
                out.push(' ');
                last_space = true;
            }
        } else {
            out.push(ch);
            last_space = false;
        }
    }
    out
}

fn push_normalized_segment(dst: &mut String, seg: &str) {
    if seg == " " {
        if !dst.is_empty() && !dst.ends_with(' ') {
            dst.push(' ');
        }
        return;
    }
    if dst.ends_with(' ') && seg.starts_with(' ') {
        dst.push_str(seg.trim_start());
    } else {
        dst.push_str(seg);
    }
}

/// Parses TTML time expressions (`hh:mm:ss.fff`, `mm:ss.fff`, `12.5s`, `12500ms`, `1.5m`, `42.5`).
pub fn parse_ttml_time_ms(raw: &str) -> Option<u64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }

    if let Some(num_str) = s.strip_suffix("ms") {
        let val: f64 = num_str.trim().parse().ok()?;
        if !val.is_finite() || val < 0.0 {
            return None;
        }
        return Some(val.round() as u64);
    }
    if let Some(num_str) = s.strip_suffix('s') {
        let val: f64 = num_str.trim().parse().ok()?;
        if !val.is_finite() || val < 0.0 {
            return None;
        }
        return Some((val * 1000.0).round() as u64);
    }
    if let Some(num_str) = s.strip_suffix('m') {
        let val: f64 = num_str.trim().parse().ok()?;
        if !val.is_finite() || val < 0.0 {
            return None;
        }
        return Some((val * 60_000.0).round() as u64);
    }

    if s.contains(':') {
        let parts: Vec<&str> = s.split(':').collect();
        match parts.as_slice() {
            [mm, ss] => {
                let mins: u64 = mm.parse().ok()?;
                let secs: f64 = ss.parse().ok()?;
                if !secs.is_finite() || secs < 0.0 {
                    return None;
                }
                return Some(
                    mins.saturating_mul(60_000)
                        .saturating_add((secs * 1000.0).round() as u64),
                );
            }
            [hh, mm, ss] => {
                let hours: u64 = hh.parse().ok()?;
                let mins: u64 = mm.parse().ok()?;
                let secs: f64 = ss.parse().ok()?;
                if !secs.is_finite() || secs < 0.0 {
                    return None;
                }
                return Some(
                    hours
                        .saturating_mul(3_600_000)
                        .saturating_add(mins.saturating_mul(60_000))
                        .saturating_add((secs * 1000.0).round() as u64),
                );
            }
            _ => return None,
        }
    }

    let secs: f64 = s.parse().ok()?;
    if !secs.is_finite() || secs < 0.0 {
        return None;
    }
    Some((secs * 1000.0).round() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ttml_time_formats() {
        assert_eq!(parse_ttml_time_ms("00:01:02.500"), Some(62_500));
        assert_eq!(parse_ttml_time_ms("01:02.50"), Some(62_500));
        assert_eq!(parse_ttml_time_ms("12.5s"), Some(12_500));
        assert_eq!(parse_ttml_time_ms("12500ms"), Some(12_500));
        assert_eq!(parse_ttml_time_ms("0.5m"), Some(30_000));
    }

    #[test]
    fn parses_line_synced_ttml() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<tt xmlns="http://www.w3.org/ns/ttml">
  <body>
    <div>
      <p begin="00:05.000" end="00:09.000">First line</p>
      <p begin="10.25s" dur="2.5s">Second line</p>
    </div>
  </body>
</tt>"#;

        let doc = parse_ttml(xml, "ttml-test").expect("line TTML");
        assert_eq!(doc.format, LyricFormat::LineSynced);
        assert_eq!(doc.lines.len(), 2);
        assert_eq!(doc.lines[0].start_ms, 5_000);
        assert_eq!(doc.lines[0].end_ms, Some(9_000));
        assert_eq!(doc.lines[1].start_ms, 10_250);
        assert_eq!(doc.lines[1].end_ms, Some(12_750));
    }

    #[test]
    fn parses_word_synced_ttml_with_translations_and_roman() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata">
  <body>
    <div>
      <p begin="00:10.000" end="00:13.000">
        <span begin="00:10.000" end="00:10.800">Hello</span> <span begin="00:10.900" end="00:11.800">world</span>
        <span ttm:role="x-roman">he-lo wald</span>
        <span ttm:role="x-translation">Xin chào thế giới</span>
      </p>
    </div>
  </body>
</tt>"#;

        let doc = parse_ttml(xml, "apple-ttml").expect("word TTML");
        assert_eq!(doc.format, LyricFormat::WordSynced);
        assert_eq!(doc.lines.len(), 1);
        let line = &doc.lines[0];
        assert_eq!(line.text, "Hello world");
        assert_eq!(line.words.len(), 2);
        assert_eq!(line.words[0].text, "Hello ");
        assert_eq!(line.words[1].text, "world");
        assert_eq!(line.roman.as_deref(), Some("he-lo wald"));
        assert_eq!(line.translation.as_deref(), Some("Xin chào thế giới"));
        assert_eq!(doc.active_word_index(0, 10_200), Some(0));
        assert_eq!(doc.active_word_index(0, 11_100), Some(1));
    }
}
