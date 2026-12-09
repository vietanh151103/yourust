//! LRC, Enhanced LRC (word-synced), and plain-text lyrics parsers.

use crate::model::{LyricFormat, LyricLine, LyricWord, LyricsDocument, LyricsError};

/// Parses standard LRC (`[mm:ss.xx]`) and Enhanced LRC (`<mm:ss.xx>word`) text.
pub fn parse_lrc(raw: &str, provider: &str) -> Result<LyricsDocument, LyricsError> {
    let cleaned = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let mut matched_title: Option<String> = None;
    let mut matched_artist: Option<String> = None;
    let mut offset_ms: i64 = 0;

    #[derive(Debug)]
    struct RawEntry {
        start_ms: u64,
        seq: usize,
        body: String,
    }

    let mut raw_entries: Vec<RawEntry> = Vec::new();
    let mut seq = 0usize;

    for raw_line in cleaned.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let mut rest = trimmed;
        let mut line_timestamps: Vec<u64> = Vec::new();
        let mut metadata_only = false;

        while rest.starts_with('[') {
            let Some(close_idx) = rest.find(']') else {
                break;
            };
            let tag = &rest[1..close_idx];
            if let Some(ms) = parse_timestamp_token(tag) {
                line_timestamps.push(ms);
                rest = &rest[close_idx + 1..];
                continue;
            }

            if line_timestamps.is_empty() {
                if let Some((key, value)) = tag.split_once(':') {
                    let key_lower = key.trim().to_ascii_lowercase();
                    let val = value.trim();
                    match key_lower.as_str() {
                        "ti" if !val.is_empty() => matched_title = Some(val.to_string()),
                        "ar" if !val.is_empty() => matched_artist = Some(val.to_string()),
                        "offset" => {
                            if let Ok(parsed) = val.parse::<i64>() {
                                offset_ms = parsed;
                            }
                        }
                        _ => {}
                    }
                    metadata_only = true;
                }
            }
            break;
        }

        if line_timestamps.is_empty() {
            if metadata_only {
                continue;
            }
            continue;
        }

        let body = rest.trim().to_string();
        for ts in line_timestamps {
            raw_entries.push(RawEntry {
                start_ms: ts,
                seq,
                body: body.clone(),
            });
            seq += 1;
        }
    }

    if raw_entries.is_empty() {
        return Err(LyricsError::Parse(
            "no timed LRC lines found in document".to_string(),
        ));
    }

    raw_entries.sort_by_key(|entry| (entry.start_ms, entry.seq));

    let mut has_word_sync = false;
    let mut lines: Vec<LyricLine> = Vec::with_capacity(raw_entries.len());

    for idx in 0..raw_entries.len() {
        let entry = &raw_entries[idx];
        let next_start = raw_entries.get(idx + 1).map(|next| next.start_ms);

        if entry.body.is_empty() {
            continue;
        }

        let (text, mut words) = parse_enhanced_words(&entry.body);
        if text.is_empty() {
            continue;
        }

        if !words.is_empty() {
            has_word_sync = true;
            for w_idx in 0..words.len() {
                let end = if let Some(next_word) = words.get(w_idx + 1) {
                    next_word.start_ms.max(words[w_idx].start_ms)
                } else {
                    next_start.unwrap_or(words[w_idx].start_ms + 4_000)
                };
                words[w_idx].end_ms = end.max(words[w_idx].start_ms);
            }
        }

        lines.push(LyricLine {
            start_ms: entry.start_ms,
            end_ms: next_start,
            text,
            words,
            roman: None,
            translation: None,
        });
    }

    if lines.is_empty() {
        return Err(LyricsError::Parse(
            "LRC document contained only empty timestamp markers".to_string(),
        ));
    }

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

/// Converts untimed plain-text lyrics into a [`LyricsDocument`] with [`LyricFormat::Plain`].
pub fn parse_plain_lyrics(raw: &str, provider: &str) -> Option<LyricsDocument> {
    let cleaned = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let lines: Vec<LyricLine> = cleaned
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| LyricLine {
            start_ms: 0,
            end_ms: None,
            text: line.to_string(),
            words: Vec::new(),
            roman: None,
            translation: None,
        })
        .collect();

    if lines.is_empty() {
        return None;
    }

    Some(LyricsDocument {
        provider: provider.to_string(),
        format: LyricFormat::Plain,
        lines,
        offset_ms: 0,
        matched_title: None,
        matched_artist: None,
        duration_secs: None,
        language: None,
        attribution: None,
    })
}

/// Parses `[mm:ss.xx]`, `[mm:ss:xx]`, `[mm:ss]`, or `[hh:mm:ss.xxx]` inner tag into milliseconds.
pub fn parse_timestamp_token(token: &str) -> Option<u64> {
    let s = token.trim();
    if s.is_empty() {
        return None;
    }

    let (base, frac_str) = if let Some((b, f)) = s.split_once('.') {
        (b, Some(f))
    } else {
        // Handle non-standard `[mm:ss:xx]` (3 colon-separated numeric segments where last is centiseconds).
        let parts: Vec<&str> = s.split(':').collect();
        if parts.len() == 3
            && parts[2].len() <= 3
            && parts.iter().all(|p| p.chars().all(|c| c.is_ascii_digit()))
        {
            let mins: u64 = parts[0].parse().ok()?;
            let secs: u64 = parts[1].parse().ok()?;
            let frac_ms = parse_fraction_ms(parts[2])?;
            return mins
                .checked_mul(60_000)?
                .checked_add(secs.checked_mul(1_000)?)?
                .checked_add(frac_ms);
        }
        (s, None)
    };

    let mut parts = base.split(':');
    let first = parts.next()?;
    let second = parts.next()?;
    let third = parts.next();
    if parts.next().is_some() {
        return None;
    }

    if !first.chars().all(|c| c.is_ascii_digit())
        || first.is_empty()
        || !second.chars().all(|c| c.is_ascii_digit())
        || second.is_empty()
    {
        return None;
    }

    let (hours, mins, secs): (u64, u64, u64) = match third {
        Some(sec_str) => {
            if sec_str.is_empty() || !sec_str.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            (
                first.parse().ok()?,
                second.parse().ok()?,
                sec_str.parse().ok()?,
            )
        }
        None => (0, first.parse().ok()?, second.parse().ok()?),
    };

    let frac_ms = match frac_str {
        Some(f) => parse_fraction_ms(f)?,
        None => 0,
    };

    hours
        .checked_mul(3_600_000)?
        .checked_add(mins.checked_mul(60_000)?)?
        .checked_add(secs.checked_mul(1_000)?)?
        .checked_add(frac_ms)
}

fn parse_fraction_ms(frac: &str) -> Option<u64> {
    if frac.is_empty() || !frac.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let digits = &frac[..frac.len().min(3)];
    let raw: u64 = digits.parse().ok()?;
    match digits.len() {
        1 => Some(raw * 100),
        2 => Some(raw * 10),
        3 => Some(raw),
        _ => None,
    }
}

fn parse_enhanced_words(body: &str) -> (String, Vec<LyricWord>) {
    let mut words: Vec<LyricWord> = Vec::new();
    let mut full_text = String::new();
    let mut cursor = 0usize;
    let mut pending_start: Option<u64> = None;

    while let Some(rel_open) = body[cursor..].find('<') {
        let open_idx = cursor + rel_open;
        let segment = &body[cursor..open_idx];
        if let Some(start_ms) = pending_start {
            if !segment.is_empty() {
                words.push(LyricWord {
                    start_ms,
                    end_ms: start_ms,
                    text: segment.to_string(),
                    roman: None,
                });
                full_text.push_str(segment);
            }
        } else if !segment.is_empty() {
            full_text.push_str(segment);
        }

        let Some(rel_close) = body[open_idx + 1..].find('>') else {
            cursor = open_idx;
            break;
        };
        let close_idx = open_idx + 1 + rel_close;
        let inner = &body[open_idx + 1..close_idx];
        if let Some(ts) = parse_timestamp_token(inner) {
            pending_start = Some(ts);
            cursor = close_idx + 1;
        } else {
            let literal = &body[open_idx..=close_idx];
            if let Some(start_ms) = pending_start {
                words.push(LyricWord {
                    start_ms,
                    end_ms: start_ms,
                    text: literal.to_string(),
                    roman: None,
                });
            }
            full_text.push_str(literal);
            cursor = close_idx + 1;
        }
    }

    let tail = &body[cursor..];
    if let Some(start_ms) = pending_start {
        if !tail.is_empty() {
            words.push(LyricWord {
                start_ms,
                end_ms: start_ms,
                text: tail.to_string(),
                roman: None,
            });
            full_text.push_str(tail);
        }
    } else if !words.is_empty() {
        full_text.push_str(tail);
    }

    if words.is_empty() {
        (body.trim().to_string(), Vec::new())
    } else {
        (full_text.trim().to_string(), words)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_lrc_multi_timestamps_offset_and_vocal_end_markers() {
        let raw = "\u{feff}[ti:Test Song]\n\
                   [ar:Test Artist]\n\
                   [offset:-250]\n\
                   [00:10.50][00:30.00]Chorus line\n\
                   [00:15.20]Second line\n\
                   [00:20.00]\n";

        let doc = parse_lrc(raw, "lrclib").expect("valid LRC");
        assert_eq!(doc.format, LyricFormat::LineSynced);
        assert_eq!(doc.offset_ms, -250);
        assert_eq!(doc.matched_title.as_deref(), Some("Test Song"));
        assert_eq!(doc.matched_artist.as_deref(), Some("Test Artist"));
        assert_eq!(doc.lines.len(), 3);

        assert_eq!(doc.lines[0].start_ms, 10_500);
        assert_eq!(doc.lines[0].end_ms, Some(15_200));
        assert_eq!(doc.lines[0].text, "Chorus line");

        assert_eq!(doc.lines[1].start_ms, 15_200);
        assert_eq!(doc.lines[1].end_ms, Some(20_000));

        assert_eq!(doc.lines[2].start_ms, 30_000);
        assert_eq!(doc.lines[2].text, "Chorus line");
        assert_eq!(doc.lines[2].end_ms, None);

        // With offset -250ms, playback position 10_700ms maps to 10_450ms -> not started yet.
        assert_eq!(doc.active_line_index(10_700), None);
        // At 10_750ms -> 10_500ms -> line 0 active.
        assert_eq!(doc.active_line_index(10_750), Some(0));
        // At 15_500ms -> 15_250ms -> line 1 active.
        assert_eq!(doc.active_line_index(15_500), Some(1));
    }

    #[test]
    fn parses_enhanced_lrc_word_timings_for_latin_and_cjk() {
        let raw = "[00:05.00]<00:05.00>Hello <00:05.40>world\n\
                   [00:08.00]<00:08.00>你<00:08.30>好\n";
        let doc = parse_lrc(raw, "test").expect("enhanced LRC");
        assert_eq!(doc.format, LyricFormat::WordSynced);
        assert_eq!(doc.lines.len(), 2);

        assert_eq!(doc.lines[0].text, "Hello world");
        assert_eq!(doc.lines[0].words.len(), 2);
        assert_eq!(doc.lines[0].words[0].start_ms, 5_000);
        assert_eq!(doc.lines[0].words[0].end_ms, 5_400);
        assert_eq!(doc.lines[0].words[1].end_ms, 8_000);
        assert_eq!(doc.active_word_index(0, 5_150), Some(0));
        assert_eq!(doc.active_word_index(0, 5_450), Some(1));

        assert_eq!(doc.lines[1].text, "你好");
        assert_eq!(doc.lines[1].words.len(), 2);
        assert_eq!(doc.lines[1].words[0].text, "你");
        assert_eq!(doc.lines[1].words[1].text, "好");
    }

    #[test]
    fn parses_plain_lyrics_and_rejects_blank_input() {
        assert!(parse_plain_lyrics("   \n  \t\n", "ytm").is_none());
        let plain = parse_plain_lyrics("Line one\n\nLine two\n", "ytm").expect("plain lyrics");
        assert_eq!(plain.format, LyricFormat::Plain);
        assert_eq!(plain.lines.len(), 2);
        assert_eq!(plain.active_line_index(1_000), None);
    }
}
