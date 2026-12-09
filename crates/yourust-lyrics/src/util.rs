//! Shared helpers: Base64 decoding, URL encoding, rate limiting, and translation/roman LRC merging.

use crate::lrc::parse_lrc;
use crate::model::{LyricsDocument, LyricsError};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const MAX_ALIGNMENT_DELTA_MS: u64 = 600;

/// Simple mutex-protected minimum request interval gate shared across HTTP providers.
#[derive(Debug)]
pub struct RateGate {
    min_interval: Duration,
    last_request: Mutex<Option<Instant>>,
}

impl RateGate {
    /// Creates a gate enforcing at least `min_interval` between calls.
    pub fn new(min_interval: Duration) -> Self {
        Self {
            min_interval,
            last_request: Mutex::new(None),
        }
    }

    /// Updates the minimum interval (useful for deterministic unit tests).
    pub fn set_min_interval(&mut self, min_interval: Duration) {
        self.min_interval = min_interval;
    }

    /// Blocks until the rate-limit slot opens.
    pub fn acquire(&self) {
        if self.min_interval.is_zero() {
            return;
        }
        let mut guard = match self.last_request.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        if let Some(prev) = *guard {
            let elapsed = prev.elapsed();
            if elapsed < self.min_interval {
                std::thread::sleep(self.min_interval - elapsed);
            }
        }
        *guard = Some(Instant::now());
    }
}

/// Percent-encodes UTF-8 bytes for URL query strings and form bodies.
pub fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Decodes standard or URL-safe Base64 (ignoring ASCII whitespace) into raw bytes.
pub fn decode_base64(input: &str) -> Result<Vec<u8>, LyricsError> {
    let mut vals: Vec<u8> = Vec::with_capacity(input.len());
    let mut pad_seen = false;

    for b in input.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            pad_seen = true;
            vals.push(0xFF);
            continue;
        }
        if pad_seen {
            return Err(LyricsError::Parse(
                "unexpected data after '=' in Base64".to_string(),
            ));
        }
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => {
                return Err(LyricsError::Parse(format!(
                    "invalid Base64 byte: 0x{b:02x}"
                )))
            }
        };
        vals.push(v);
    }

    if vals.is_empty() {
        return Ok(Vec::new());
    }

    // Handle unpadded Base64 cleanly by appending implicit '=' markers.
    while !vals.len().is_multiple_of(4) {
        vals.push(0xFF);
    }

    let mut out = Vec::with_capacity((vals.len() / 4) * 3);
    for &[a, b, c, d] in vals.as_chunks::<4>().0 {
        if a == 0xFF || b == 0xFF {
            return Err(LyricsError::Parse("invalid Base64 padding".to_string()));
        }
        out.push((a << 2) | (b >> 4));
        if c != 0xFF {
            out.push((b << 4) | (c >> 2));
            if d != 0xFF {
                out.push((c << 6) | d);
            }
        } else if d != 0xFF {
            return Err(LyricsError::Parse(
                "invalid Base64 trailing padding".to_string(),
            ));
        }
    }

    Ok(out)
}

/// Parses `[start_ms,dur_ms]` prefix used by QRC, KRC, and YRC lines.
pub fn parse_ms_pair_prefix(line: &str) -> Option<(u64, u64, &str)> {
    let rest = line.strip_prefix('[')?;
    let close = rest.find(']')?;
    let inner = &rest[..close];
    let (a_str, b_str) = inner.split_once(',')?;
    let start_ms: u64 = a_str.trim().parse().ok()?;
    let dur_ms: u64 = b_str.trim().parse().ok()?;
    Some((start_ms, dur_ms, &rest[close + 1..]))
}

/// Updates shared metadata (`ti`, `ar`, `offset`) when a `[tag:val]` bracket line is seen.
pub fn try_apply_bracket_metadata(
    trimmed: &str,
    matched_title: &mut Option<String>,
    matched_artist: &mut Option<String>,
    offset_ms: &mut i64,
) -> bool {
    let Some(inner) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) else {
        return false;
    };
    let Some((key, value)) = inner.split_once(':') else {
        return false;
    };
    let key_lower = key.trim().to_ascii_lowercase();
    let val = value.trim();
    match key_lower.as_str() {
        "ti" => {
            if !val.is_empty() {
                *matched_title = Some(val.to_string());
            }
            true
        }
        "ar" => {
            if !val.is_empty() {
                *matched_artist = Some(val.to_string());
            }
            true
        }
        "offset" => {
            if let Ok(parsed) = val.parse::<i64>() {
                *offset_ms = parsed;
            }
            true
        }
        "al" | "by" | "total" | "hash" | "sign" | "qq" => true,
        _ => false,
    }
}

/// Attaches timestamp-aligned translation LRC lines to `doc` when no translation is already set.
pub fn merge_translation_lrc(doc: &mut LyricsDocument, translation_lrc: &str) {
    merge_timed_layer(doc, translation_lrc, true);
}

/// Attaches timestamp-aligned romanization LRC lines to `doc` when no romanization is already set.
pub fn merge_roman_lrc(doc: &mut LyricsDocument, roman_lrc: &str) {
    merge_timed_layer(doc, roman_lrc, false);
}

fn merge_timed_layer(doc: &mut LyricsDocument, raw_lrc: &str, is_translation: bool) {
    if doc.lines.is_empty() || raw_lrc.trim().is_empty() {
        return;
    }
    let Ok(parsed) = parse_lrc(raw_lrc, "layer") else {
        return;
    };
    for extra_line in parsed.lines {
        let text = extra_line.text.trim();
        if text.is_empty() || text == "//" {
            continue;
        }
        if let Some((_, target)) = doc
            .lines
            .iter_mut()
            .filter_map(|line| {
                let occupied = if is_translation {
                    line.translation.is_some()
                } else {
                    line.roman.is_some()
                };
                if occupied {
                    return None;
                }
                let diff = line.start_ms.abs_diff(extra_line.start_ms);
                if diff <= MAX_ALIGNMENT_DELTA_MS {
                    Some((diff, line))
                } else {
                    None
                }
            })
            .min_by_key(|(diff, _)| *diff)
        {
            if is_translation {
                target.translation = Some(text.to_string());
            } else {
                target.roman = Some(text.to_string());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{LyricFormat, LyricLine};

    #[test]
    fn decodes_standard_and_unpadded_base64() {
        assert_eq!(
            decode_base64("SGVsbG8sIFdvcmxkIQ==").expect("standard b64"),
            b"Hello, World!"
        );
        assert_eq!(
            decode_base64("SGVs\nbG8sIFdvcmxkIQ").expect("unpadded with newline"),
            b"Hello, World!"
        );
        assert!(decode_base64("!!!").is_err());
    }

    #[test]
    fn merges_translation_and_roman_lrc_within_tolerance() {
        let mut doc = LyricsDocument {
            provider: "netease".to_string(),
            format: LyricFormat::LineSynced,
            lines: vec![
                LyricLine {
                    start_ms: 10_000,
                    end_ms: Some(14_000),
                    text: "사랑해".to_string(),
                    words: Vec::new(),
                    roman: None,
                    translation: None,
                },
                LyricLine {
                    start_ms: 15_000,
                    end_ms: Some(19_000),
                    text: "안녕".to_string(),
                    words: Vec::new(),
                    roman: None,
                    translation: None,
                },
            ],
            offset_ms: 0,
            matched_title: None,
            matched_artist: None,
            duration_secs: None,
            language: None,
            attribution: None,
        };

        merge_translation_lrc(
            &mut doc,
            "[00:10.12]Anh yêu em\n[00:15.00]//\n[00:55.00]Quá xa không khớp\n",
        );
        merge_roman_lrc(&mut doc, "[00:10.05]saranghae\n");

        assert_eq!(doc.lines[0].translation.as_deref(), Some("Anh yêu em"));
        assert_eq!(doc.lines[0].roman.as_deref(), Some("saranghae"));
        assert_eq!(doc.lines[1].translation, None);
    }
}
