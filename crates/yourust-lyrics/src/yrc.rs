//! NetEase Cloud Music YRC word-synchronized lyrics parser.

use crate::model::{LyricFormat, LyricLine, LyricWord, LyricsDocument, LyricsError};
use crate::util::{parse_ms_pair_prefix, try_apply_bracket_metadata};

/// Parses NetEase Cloud Music YRC text (skipping JSON credit header lines).
pub fn parse_yrc(raw: &str, provider: &str) -> Result<LyricsDocument, LyricsError> {
    let cleaned = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let mut matched_title: Option<String> = None;
    let mut matched_artist: Option<String> = None;
    let mut offset_ms: i64 = 0;

    let mut lines: Vec<LyricLine> = Vec::new();
    let mut has_word_sync = false;

    for raw_line in cleaned.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || (trimmed.starts_with('{') && trimmed.ends_with('}')) {
            continue;
        }

        if let Some((line_start_ms, line_dur_ms, body)) = parse_ms_pair_prefix(trimmed) {
            let (text, words) = parse_yrc_words(body);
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
            "YRC document contained no timed lyric lines".to_string(),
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

fn parse_yrc_words(body: &str) -> (String, Vec<LyricWord>) {
    let mut words: Vec<LyricWord> = Vec::new();
    let mut full_text = String::new();
    let mut cursor = 0usize;
    let mut pending: Option<(u64, u64)> = None;

    while let Some(rel_open) = body[cursor..].find('(') {
        let open_idx = cursor + rel_open;
        let Some(rel_close) = body[open_idx + 1..].find(')') else {
            break;
        };
        let close_idx = open_idx + 1 + rel_close;
        let inner = &body[open_idx + 1..close_idx];

        if let Some((w_start, w_dur)) = parse_yrc_word_tag(inner) {
            let between = &body[cursor..open_idx];
            if let Some((prev_start, prev_dur)) = pending {
                if !between.is_empty() {
                    words.push(LyricWord {
                        start_ms: prev_start,
                        end_ms: prev_start.saturating_add(prev_dur),
                        text: between.to_string(),
                        roman: None,
                    });
                    full_text.push_str(between);
                }
            } else if !between.is_empty() {
                full_text.push_str(between);
            }
            pending = Some((w_start, w_dur));
            cursor = close_idx + 1;
        } else {
            // Skip non-timing parenthetical content inside a lyric word without breaking pending tag.
            if let Some((prev_start, prev_dur)) = pending {
                let slice = &body[cursor..=close_idx];
                words.push(LyricWord {
                    start_ms: prev_start,
                    end_ms: prev_start.saturating_add(prev_dur),
                    text: slice.to_string(),
                    roman: None,
                });
                full_text.push_str(slice);
                pending = None;
            } else {
                full_text.push_str(&body[cursor..=close_idx]);
            }
            cursor = close_idx + 1;
        }
    }

    let tail = &body[cursor..];
    if let Some((w_start, w_dur)) = pending {
        if !tail.is_empty() {
            words.push(LyricWord {
                start_ms: w_start,
                end_ms: w_start.saturating_add(w_dur),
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

fn parse_yrc_word_tag(inner: &str) -> Option<(u64, u64)> {
    let mut parts = inner.split(',');
    let start_ms: u64 = parts.next()?.trim().parse().ok()?;
    let dur_ms: u64 = parts.next()?.trim().parse().ok()?;
    let _flag: u64 = parts.next()?.trim().parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((start_ms, dur_ms))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_netease_yrc_skipping_json_credits_and_tracking_word_times() {
        let raw = concat!(
            "{\"t\":0,\"c\":[{\"tx\":\"作词: \"},{\"tx\":\"Tester\"}]}\n",
            "[12000,2200](12000,600,0)Starlight (12600,1000,0)glow\n",
            "[15000,1000](15000,500,0)夜(15500,500,0)空\n"
        );

        let doc = parse_yrc(raw, "netease").expect("parse YRC");
        assert_eq!(doc.format, LyricFormat::WordSynced);
        assert_eq!(doc.lines.len(), 2);

        assert_eq!(doc.lines[0].text, "Starlight glow");
        assert_eq!(doc.lines[0].words.len(), 2);
        assert_eq!(doc.lines[0].words[0].start_ms, 12_000);
        assert_eq!(doc.lines[0].words[0].end_ms, 12_600);
        assert_eq!(doc.lines[0].words[1].text, "glow");
        assert_eq!(doc.lines[0].words[1].end_ms, 13_600);
        assert_eq!(doc.active_word_index(0, 12_300), Some(0));
        assert_eq!(doc.active_word_index(0, 12_900), Some(1));

        assert_eq!(doc.lines[1].text, "夜空");
    }
}
