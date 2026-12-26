//! Transliteration for Chinese (pinyin with word segmentation), Korean (Revised Romanization),
//! and Japanese (Kanji + Kana to Hepburn Romaji via `lindera` + `wana_kana`).

pub mod chinese;
pub mod japanese;
pub mod korean;
pub mod script;

pub use chinese::{map_chinese_words, transliterate_chinese_line};
pub use japanese::{
    map_japanese_words, set_auto_download_enabled, set_dictionary_dir, transliterate_japanese_line,
};
pub use korean::{map_korean_words, transliterate_korean_line};
pub use script::{
    detect_script, is_cantonese_tag, is_japanese_tag, looks_like_cantonese_lyrics,
    looks_like_japanese_lyrics, ScriptKind,
};

/// Output of per-word transliteration mapping used for synchronized word highlighting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslitResult {
    pub script: ScriptKind,
    pub line_roman: Option<String>,
    pub word_romans: Vec<Option<String>>,
}

/// Transliterates a single lyric line according to its detected Unicode script.
///
/// Returns `None` for Latin scripts or Cantonese Chinese tracks.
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
        ScriptKind::Japanese => {
            let rom = transliterate_japanese_line(trimmed);
            if rom.is_empty() || rom == trimmed {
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
        ScriptKind::Latin => None,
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
        ScriptKind::Japanese => {
            let (full, words) = map_japanese_words(line, word_texts);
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
        ScriptKind::Latin => TranslitResult {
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
    fn respects_cantonese_disable_japanese_romaji_and_any_ascii_fallback() {
        assert_eq!(transliterate_line("Blinding Lights", false), None);
        assert_eq!(
            transliterate_line("ひらがな", false).as_deref(),
            Some("hiragana")
        );
        assert!(transliterate_line("夜に駆ける", false).is_some());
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
