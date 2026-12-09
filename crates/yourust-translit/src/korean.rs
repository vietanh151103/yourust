//! Korean Hangul → Revised Romanization with phonological rules and per-block sync mapping.

use crate::script::is_hangul;

const HANGUL_BASE: u32 = 0xAC00;
const HANGUL_END: u32 = 0xD7A3;

const CHO_COUNT: usize = 19;
const JUNG_COUNT: usize = 21;
const JONG_COUNT: usize = 28;

// Initials (Choseong, 0..19):
// 0:ㄱ 1:ㄲ 2:ㄴ 3:ㄷ 4:ㄸ 5:ㄹ 6:ㅁ 7:ㅂ 8:ㅃ 9:ㅅ 10:ㅆ 11:ㅇ 12:ㅈ 13:ㅉ 14:ㅊ 15:ㅋ 16:ㅌ 17:ㅍ 18:ㅎ
const RR_INITIAL: [&str; CHO_COUNT] = [
    "g", "kk", "n", "d", "tt", "r", "m", "b", "pp", "s", "ss", "", "j", "jj", "ch", "k", "t", "p",
    "h",
];

// Medials (Jungseong, 0..21)
const RR_MEDIAL: [&str; JUNG_COUNT] = [
    "a", "ae", "ya", "yae", "eo", "e", "yeo", "ye", "o", "wa", "wae", "oe", "yo", "u", "wo", "we",
    "wi", "yu", "eu", "ui", "i",
];

const CHO_IEUNG: usize = 11;
const CHO_RIEUL: usize = 5;
const CHO_NIEUN: usize = 2;
const CHO_MIEUM: usize = 6;
const CHO_HIEUT: usize = 18;

const JUNG_I: usize = 20;

const JONG_NONE: usize = 0;
const JONG_GIYEOK: usize = 1;
const JONG_NIEUN: usize = 4;
const JONG_DIGEUT: usize = 7;
const JONG_RIEUL: usize = 8;
const JONG_MIEUM: usize = 16;
const JONG_BIEUP: usize = 17;
const JONG_IEUNG: usize = 21;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Syllable {
    cho: usize,
    jung: usize,
    jong: usize,
}

impl Syllable {
    fn from_char(ch: char) -> Option<Self> {
        let code = u32::from(ch);
        if !(HANGUL_BASE..=HANGUL_END).contains(&code) {
            return None;
        }
        let offset = (code - HANGUL_BASE) as usize;
        let jong = offset % JONG_COUNT;
        let jung = (offset / JONG_COUNT) % JUNG_COUNT;
        let cho = offset / (JUNG_COUNT * JONG_COUNT);
        Some(Self { cho, jung, jong })
    }

    fn romanize(self, prev_jong: Option<usize>) -> String {
        let initial = if self.cho == CHO_RIEUL && prev_jong == Some(JONG_RIEUL) {
            "l"
        } else {
            RR_INITIAL[self.cho]
        };
        let medial = RR_MEDIAL[self.jung];
        let coda = rr_coda(self.jong);
        format!("{initial}{medial}{coda}")
    }
}

fn rr_coda(jong: usize) -> &'static str {
    match jong {
        JONG_NONE => "",
        1 | 2 | 24 => "k",
        4 => "n",
        7 | 19 | 20 | 22 | 23 | 25 => "t",
        8 => "l",
        16 => "m",
        17 | 26 => "p",
        21 => "ng",
        3 | 9 => "k",
        5 | 6 => "n",
        10 => "m",
        11..=13 | 15 => "l",
        14 | 18 => "p",
        27 => "t",
        _ => "",
    }
}

fn neutralize_jong(jong: usize) -> usize {
    match jong {
        0 => 0,
        1..=3 | 9 | 24 => JONG_GIYEOK,
        4..=6 => JONG_NIEUN,
        7 | 19 | 20 | 22 | 23 | 25 | 27 => JONG_DIGEUT,
        8 | 11 | 12 | 13 | 15 => JONG_RIEUL,
        10 | 16 => JONG_MIEUM,
        14 | 17 | 18 | 26 => JONG_BIEUP,
        21 => JONG_IEUNG,
        _ => 0,
    }
}

fn single_liaison_cho(jong: usize) -> Option<usize> {
    match jong {
        1 => Some(0),   // ㄱ
        2 => Some(1),   // ㄲ
        4 => Some(2),   // ㄴ
        7 => Some(3),   // ㄷ
        8 => Some(5),   // ㄹ
        16 => Some(6),  // ㅁ
        17 => Some(7),  // ㅂ
        19 => Some(9),  // ㅅ
        20 => Some(10), // ㅆ
        22 => Some(12), // ㅈ
        23 => Some(14), // ㅊ
        24 => Some(15), // ㅋ
        25 => Some(16), // ㅌ
        26 => Some(17), // ㅍ
        _ => None,
    }
}

fn compound_liaison_split(jong: usize) -> Option<(usize, usize)> {
    match jong {
        3 => Some((1, 10)),   // ㄳ -> ㄱ + ㅆ
        5 => Some((4, 12)),   // ㄵ -> ㄴ + ㅈ
        9 => Some((8, 0)),    // ㄺ -> ㄹ + ㄱ
        10 => Some((8, 6)),   // ㄻ -> ㄹ + ㅁ
        11 => Some((8, 7)),   // ㄼ -> ㄹ + ㅂ
        12 => Some((8, 10)),  // ㄽ -> ㄹ + ㅆ
        14 => Some((8, 17)),  // ㄿ -> ㄹ + ㅍ
        18 => Some((17, 10)), // ㅄ -> ㅂ + ㅆ
        _ => None,
    }
}

fn apply_phonological_rules(syls: &mut [Syllable]) {
    if syls.is_empty() {
        return;
    }

    // 1. Palatalization (ㄷ/ㅌ/ㄾ + 이 -> ㅈ/ㅊ) before liaison.
    for i in 0..syls.len().saturating_sub(1) {
        if syls[i + 1].cho == CHO_IEUNG && syls[i + 1].jung == JUNG_I {
            match syls[i].jong {
                7 => {
                    syls[i].jong = JONG_NONE;
                    syls[i + 1].cho = 12; // ㅈ
                }
                25 => {
                    syls[i].jong = JONG_NONE;
                    syls[i + 1].cho = 14; // ㅊ
                }
                13 => {
                    syls[i].jong = JONG_RIEUL;
                    syls[i + 1].cho = 14; // ㅊ
                }
                _ => {}
            }
        }
    }

    // 2. ㅎ deletion before vowel (ㅇ) and ㅎ coalescence into aspirated stops.
    for i in 0..syls.len().saturating_sub(1) {
        if syls[i + 1].cho == CHO_IEUNG {
            match syls[i].jong {
                27 => syls[i].jong = JONG_NONE,  // ㅎ dropped
                6 => syls[i].jong = JONG_NIEUN,  // ㄶ -> ㄴ (liaises next)
                15 => syls[i].jong = JONG_RIEUL, // ㅀ -> ㄹ (liaises next)
                _ => {}
            }
        } else if matches!(syls[i].jong, 27 | 6 | 15) {
            let aspirated = match syls[i + 1].cho {
                0 => Some(15),  // ㄱ -> ㅋ
                3 => Some(16),  // ㄷ -> ㅌ
                7 => Some(17),  // ㅂ -> ㅍ
                12 => Some(14), // ㅈ -> ㅊ
                _ => None,
            };
            if let Some(new_cho) = aspirated {
                syls[i + 1].cho = new_cho;
                syls[i].jong = match syls[i].jong {
                    6 => JONG_NIEUN,
                    15 => JONG_RIEUL,
                    _ => JONG_NONE,
                };
            }
        } else if syls[i + 1].cho == CHO_HIEUT {
            let updated = match syls[i].jong {
                1 | 2 | 24 | 3 => Some((JONG_NONE, 15)), // ㄱ/ㄲ/ㅋ/ㄳ + ㅎ -> ㅋ
                9 => Some((JONG_RIEUL, 15)),             // ㄺ + ㅎ -> ㄹ + ㅋ
                7 | 19 | 20 | 25 => Some((JONG_NONE, 16)), // ㄷ/ㅅ/ㅆ/ㅌ + ㅎ -> ㅌ
                22 | 23 => Some((JONG_NONE, 14)),        // ㅈ/ㅊ + ㅎ -> ㅊ
                5 => Some((JONG_NIEUN, 14)),             // ㄵ + ㅎ -> ㄴ + ㅊ
                17 | 26 | 18 => Some((JONG_NONE, 17)),   // ㅂ/ㅍ/ㅄ + ㅎ -> ㅍ
                11 | 14 => Some((JONG_RIEUL, 17)),       // ㄼ/ㄿ + ㅎ -> ㄹ + ㅍ
                _ => None,
            };
            if let Some((new_jong, new_cho)) = updated {
                syls[i].jong = new_jong;
                syls[i + 1].cho = new_cho;
            }
        }
    }

    // 3. Liaison (연음): consonant coda shifts across empty initial ㅇ.
    for i in 0..syls.len().saturating_sub(1) {
        if syls[i + 1].cho == CHO_IEUNG && syls[i].jong != JONG_NONE && syls[i].jong != JONG_IEUNG {
            if let Some(moved_cho) = single_liaison_cho(syls[i].jong) {
                syls[i].jong = JONG_NONE;
                syls[i + 1].cho = moved_cho;
            } else if let Some((stay_jong, moved_cho)) = compound_liaison_split(syls[i].jong) {
                syls[i].jong = stay_jong;
                syls[i + 1].cho = moved_cho;
            }
        }
    }

    // 4. Neutralize all remaining codas to the 7 representative finals.
    for s in syls.iter_mut() {
        s.jong = neutralize_jong(s.jong);
    }

    // 5. Nasalization (비음화): stops before ㄴ/ㅁ -> nasal; stops/nasals before ㄹ.
    for i in 0..syls.len().saturating_sub(1) {
        let next_cho = syls[i + 1].cho;
        if next_cho == CHO_NIEUN || next_cho == CHO_MIEUM {
            syls[i].jong = match syls[i].jong {
                JONG_GIYEOK => JONG_IEUNG,
                JONG_DIGEUT => JONG_NIEUN,
                JONG_BIEUP => JONG_MIEUM,
                other => other,
            };
        } else if next_cho == CHO_RIEUL {
            match syls[i].jong {
                JONG_MIEUM | JONG_IEUNG => {
                    syls[i + 1].cho = CHO_NIEUN;
                }
                JONG_GIYEOK => {
                    syls[i].jong = JONG_IEUNG;
                    syls[i + 1].cho = CHO_NIEUN;
                }
                JONG_BIEUP => {
                    syls[i].jong = JONG_MIEUM;
                    syls[i + 1].cho = CHO_NIEUN;
                }
                _ => {}
            }
        }
    }

    // 6. Liquidization (유음화): ㄴ+ㄹ -> ㄹ+ㄹ and ㄹ+ㄴ -> ㄹ+ㄹ.
    for i in 0..syls.len().saturating_sub(1) {
        if syls[i].jong == JONG_NIEUN && syls[i + 1].cho == CHO_RIEUL {
            syls[i].jong = JONG_RIEUL;
        } else if syls[i].jong == JONG_RIEUL && syls[i + 1].cho == CHO_NIEUN {
            syls[i + 1].cho = CHO_RIEUL;
        }
    }
}

fn romanize_hangul_run(run: &str) -> Vec<String> {
    let chars: Vec<char> = run.chars().collect();
    let mut syls = Vec::with_capacity(chars.len());
    let mut is_block = Vec::with_capacity(chars.len());

    for &ch in &chars {
        if let Some(s) = Syllable::from_char(ch) {
            syls.push(s);
            is_block.push(true);
        } else {
            is_block.push(false);
        }
    }

    apply_phonological_rules(&mut syls);

    let mut out = Vec::with_capacity(chars.len());
    let mut syl_idx = 0usize;
    let mut prev_jong: Option<usize> = None;

    for (idx, &ch) in chars.iter().enumerate() {
        if is_block[idx] {
            let s = syls[syl_idx];
            out.push(s.romanize(prev_jong));
            prev_jong = Some(s.jong);
            syl_idx += 1;
        } else {
            out.push(any_ascii::any_ascii(&ch.to_string()));
            prev_jong = None;
        }
    }

    out
}

/// Converts a Korean lyric line into Revised Romanization with full sound-change rules.
pub fn transliterate_korean_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len() * 3);
    let mut chars = line.char_indices().peekable();

    while let Some(&(start_byte, ch)) = chars.peek() {
        if is_hangul(ch) {
            let mut end_byte = start_byte + ch.len_utf8();
            chars.next();
            while let Some(&(nb, nch)) = chars.peek() {
                if is_hangul(nch) {
                    end_byte = nb + nch.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            let block_romans = romanize_hangul_run(&line[start_byte..end_byte]);
            for part in block_romans {
                out.push_str(&part);
            }
        } else {
            out.push(ch);
            chars.next();
        }
    }

    out.trim().to_string()
}

/// Applies phonological rules across the full line (including adjacent timed Hangul blocks)
/// and maps each transformed syllable back to its corresponding word token.
pub fn map_korean_words(line: &str, word_texts: &[&str]) -> (String, Vec<Option<String>>) {
    let line_roman = transliterate_korean_line(line);

    let mut block_romans: Vec<String> = Vec::new();
    let mut idx = 0usize;
    while idx < line.len() {
        let rest = &line[idx..];
        let Some(first_ch) = rest.chars().next() else {
            break;
        };
        if is_hangul(first_ch) {
            let mut run_len = first_ch.len_utf8();
            for ch in rest[run_len..].chars() {
                if is_hangul(ch) {
                    run_len += ch.len_utf8();
                } else {
                    break;
                }
            }
            block_romans.extend(romanize_hangul_run(&rest[..run_len]));
            idx += run_len;
        } else {
            idx += first_ch.len_utf8();
        }
    }

    let mut cursor = 0usize;
    let mut mapped = Vec::with_capacity(word_texts.len());

    for &tok in word_texts {
        let hangul_count = tok.chars().filter(|&c| is_hangul(c)).count();
        if hangul_count > 0 {
            if cursor + hangul_count <= block_romans.len() {
                let joined = block_romans[cursor..cursor + hangul_count].join("");
                cursor += hangul_count;
                mapped.push(Some(joined));
            } else {
                let fallback = transliterate_korean_line(tok);
                mapped.push(if fallback.is_empty() {
                    None
                } else {
                    Some(fallback)
                });
            }
        } else {
            let trimmed = tok.trim();
            if trimmed.chars().any(|c| c.is_alphanumeric()) {
                mapped.push(Some(trimmed.to_string()));
            } else {
                mapped.push(None);
            }
        }
    }

    (line_roman, mapped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn satisfies_all_required_korean_phonological_rules() {
        let cases = [
            ("한국어", "hangugeo"),
            ("음악", "eumak"),
            ("국물", "gungmul"),
            ("신라", "silla"),
            ("좋다", "jota"),
            ("좋아", "joa"),
            ("같이", "gachi"),
            ("꽃이", "kkochi"),
            ("있어", "isseo"),
            ("사랑해", "saranghae"),
            ("넣어", "neoeo"),
            ("학교", "hakgyo"),
        ];
        for (input, expected) in cases {
            assert_eq!(transliterate_korean_line(input), expected, "input={input}");
        }
    }

    #[test]
    fn maps_liaison_and_sound_changes_back_to_individual_syllable_tokens() {
        let (line1, words1) = map_korean_words("음악", &["음", "악"]);
        assert_eq!(line1, "eumak");
        assert_eq!(
            words1,
            vec![Some("eu".to_string()), Some("mak".to_string())]
        );

        let (line2, words2) = map_korean_words("한국어", &["한", "국", "어"]);
        assert_eq!(line2, "hangugeo");
        assert_eq!(
            words2,
            vec![
                Some("han".to_string()),
                Some("gu".to_string()),
                Some("geo".to_string()),
            ]
        );

        let (line3, words3) = map_korean_words("같이 신라", &["같", "이 ", "신", "라"]);
        assert_eq!(line3, "gachi silla");
        assert_eq!(
            words3,
            vec![
                Some("ga".to_string()),
                Some("chi".to_string()),
                Some("sil".to_string()),
                Some("la".to_string()),
            ]
        );
    }
}
