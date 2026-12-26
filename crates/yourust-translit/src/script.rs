//! Unicode script classification and Cantonese lyric detection.

/// Detected script category for a lyric line or token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptKind {
    Chinese,
    Korean,
    Japanese,
    Latin,
    Other,
}

/// Returns `true` if `ch` is a Hangul Syllable or Jamo character.
pub(crate) fn is_hangul(ch: char) -> bool {
    matches!(
        ch,
        '\u{1100}'..='\u{11FF}' | '\u{3130}'..='\u{318F}' | '\u{AC00}'..='\u{D7A3}'
    )
}

/// Returns `true` if `ch` is Hiragana or Katakana.
pub(crate) fn is_kana(ch: char) -> bool {
    matches!(
        ch,
        '\u{3040}'..='\u{309F}' | '\u{30A0}'..='\u{30FF}' | '\u{FF66}'..='\u{FF9F}'
    )
}

/// Returns `true` if `ch` is a CJK Unified or Compatibility Ideograph.
pub(crate) fn is_hanzi(ch: char) -> bool {
    matches!(
        ch,
        '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}'
    )
}

/// Classifies a lyric line by Unicode script ranges (per `yourust-translit` rules).
///
/// - Any Hangul -> `Korean`
/// - Any Kana (even mixed with Kanji) -> `Japanese`
/// - Hanzi without Kana -> `Chinese`
/// - Other non-Latin alphabetic scripts -> `Other`
/// - Otherwise -> `Latin`
pub fn detect_script(line: &str) -> ScriptKind {
    let mut has_hanzi = false;
    let mut has_other_alpha = false;

    for ch in line.chars() {
        if is_hangul(ch) {
            return ScriptKind::Korean;
        }
        if is_kana(ch) {
            return ScriptKind::Japanese;
        }
        if is_hanzi(ch) {
            has_hanzi = true;
            continue;
        }
        if ch.is_alphabetic() && !is_latin_char(ch) {
            has_other_alpha = true;
        }
    }

    if has_hanzi {
        ScriptKind::Chinese
    } else if has_other_alpha {
        ScriptKind::Other
    } else {
        ScriptKind::Latin
    }
}

/// Checks whether a provider language tag indicates Cantonese (`yue`, `zh-HK`, `粤语`, etc.).
pub fn is_cantonese_tag(tag: &str) -> bool {
    let lower = tag.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    lower == "yue"
        || lower.starts_with("yue-")
        || lower.starts_with("yue_")
        || lower == "zh-hk"
        || lower == "zh_hk"
        || lower == "zh-yue"
        || lower == "zh_yue"
        || lower.contains("cantonese")
        || tag.contains("粤语")
        || tag.contains("粵語")
        || tag.contains("广东话")
        || tag.contains("廣東話")
}

/// Checks whether a provider language tag indicates Japanese (`ja`, `ja-JP`, `jpn`, `日本語`, etc.).
pub fn is_japanese_tag(tag: &str) -> bool {
    let lower = tag.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    lower == "ja"
        || lower.starts_with("ja-")
        || lower.starts_with("ja_")
        || lower == "jpn"
        || lower.contains("japanese")
        || tag.contains("日本語")
}

/// Returns `true` when any line in `lines` contains Hiragana or Katakana.
pub fn looks_like_japanese_lyrics(lines: &[&str]) -> bool {
    lines.iter().any(|line| line.chars().any(is_kana))
}

/// Heuristic detector for Cantonese lyrics when no provider language tag is present.
pub fn looks_like_cantonese_lyrics(lines: &[&str]) -> bool {
    const CANTONESE_MARKERS: [char; 14] = [
        '佢', '咗', '喺', '嘅', '唔', '冇', '啲', '咁', '嗰', '嘢', '睇', '嚟', '畀', '咩',
    ];
    let mut distinct = [false; 14];
    let mut total_hits = 0usize;

    for line in lines {
        for ch in line.chars() {
            if let Some(pos) = CANTONESE_MARKERS.iter().position(|&m| m == ch) {
                distinct[pos] = true;
                total_hits += 1;
            }
        }
    }

    let distinct_count = distinct.iter().filter(|&&seen| seen).count();
    distinct_count >= 2 || total_hits >= 3
}

fn is_latin_char(ch: char) -> bool {
    ch.is_ascii_alphabetic()
        || matches!(
            ch,
            '\u{00C0}'..='\u{024F}' | '\u{1E00}'..='\u{1EFF}'
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_korean_chinese_japanese_latin_and_other_scripts() {
        assert_eq!(detect_script("한국어 노래 Hello"), ScriptKind::Korean);
        assert_eq!(detect_script("晴天的故事"), ScriptKind::Chinese);
        assert_eq!(detect_script("音樂與快樂"), ScriptKind::Chinese);
        assert_eq!(detect_script("夜に駆ける"), ScriptKind::Japanese);
        assert_eq!(detect_script("カタカナ"), ScriptKind::Japanese);
        assert_eq!(detect_script("Blinding Lights café"), ScriptKind::Latin);
        assert_eq!(detect_script("Привет мир"), ScriptKind::Other);
    }

    #[test]
    fn detects_cantonese_tags_and_exclusive_characters() {
        assert!(is_cantonese_tag("yue"));
        assert!(is_cantonese_tag("zh-HK"));
        assert!(is_cantonese_tag("粤语"));
        assert!(!is_cantonese_tag("zh-CN"));

        assert!(looks_like_cantonese_lyrics(&["佢喺度睇戲", "唔係咁嘅"]));
        assert!(!looks_like_cantonese_lyrics(&[
            "我喜欢你的眼睛",
            "音乐让我快乐"
        ]));
    }
}
