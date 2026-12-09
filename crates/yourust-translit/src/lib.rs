//! Transliteration for Chinese (pinyin with word segmentation) and Korean (Revised Romanization).

pub mod chinese;
pub mod korean;
pub mod script;

pub use chinese::{map_chinese_words, transliterate_chinese_line};
pub use korean::{map_korean_words, transliterate_korean_line};
pub use script::{detect_script, is_cantonese_tag, looks_like_cantonese_lyrics, ScriptKind};

/// Output of per-word transliteration mapping used for synchronized word highlighting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslitResult {
    pub script: ScriptKind,
    pub line_roman: Option<String>,
    pub word_romans: Vec<Option<String>>,
}

/// Transliterates a single lyric line according to its detected Unicode script.
///
/// Returns `None` for Latin, Japanese (out of T10 scope), or Cantonese Chinese tracks.
pub fn transliterate_line(line: &str, is_cantonese: bool) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }

    match detect_script(trimmed) {
        ScriptKind::Korean => {
            let rom = transliterate_korean_line(trimmed);
            if rom.is_empty() {
                None
            } else {
                Some(rom)
            }
        }
        ScriptKind::Chinese => {
            if is_cantonese {
                return None;
            }
            let rom = transliterate_chinese_line(trimmed);
            if rom.is_empty() {
                None
            } else {
                Some(rom)
            }
        }
        ScriptKind::Other => {
            let ascii = any_ascii::any_ascii(trimmed);
            let clean = ascii.trim();
            if clean.is_empty() || clean == trimmed {
                None
            } else {
                Some(clean.to_string())
            }
        }
        ScriptKind::Latin | ScriptKind::Japanese => None,
    }
}

/// Transliterates `line` and aligns converted blocks back onto `word_texts` for word syncing.
pub fn transliterate_word_tokens(
    line: &str,
    word_texts: &[&str],
    is_cantonese: bool,
) -> TranslitResult {
    let script = detect_script(line);
    match script {
        ScriptKind::Korean => {
            let (full, words) = map_korean_words(line, word_texts);
            TranslitResult {
                script,
                line_roman: if full.is_empty() { None } else { Some(full) },
                word_romans: words,
            }
        }
        ScriptKind::Chinese => {
            if is_cantonese {
                return TranslitResult {
                    script,
                    line_roman: None,
                    word_romans: vec![None; word_texts.len()],
                };
            }
            let (full, words) = map_chinese_words(line, word_texts);
            TranslitResult {
                script,
                line_roman: if full.is_empty() { None } else { Some(full) },
                word_romans: words,
            }
        }
        ScriptKind::Other => {
            let full = transliterate_line(line, is_cantonese);
            let words = word_texts
                .iter()
                .map(|w| {
                    let ascii = any_ascii::any_ascii(w);
                    let clean = ascii.trim();
                    if clean.is_empty() {
                        None
                    } else {
                        Some(clean.to_string())
                    }
                })
                .collect();
            TranslitResult {
                script,
                line_roman: full,
                word_romans: words,
            }
        }
        ScriptKind::Latin | ScriptKind::Japanese => TranslitResult {
            script,
            line_roman: None,
            word_romans: vec![None; word_texts.len()],
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn respects_cantonese_disable_and_any_ascii_fallback() {
        assert_eq!(transliterate_line("Blinding Lights", false), None);
        assert_eq!(transliterate_line("夜に駆ける", false), None);
        assert_eq!(transliterate_line("喜欢你", true), None);
        assert_eq!(
            transliterate_line("喜欢你", false).as_deref(),
            Some("xǐhuan nǐ")
        );
        assert_eq!(
            transliterate_line("Привет", false).as_deref(),
            Some("Privet")
        );
    }
}
