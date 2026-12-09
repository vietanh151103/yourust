//! Chinese (Simplified & Traditional) word-segmented tone-marked pinyin converter.

use crate::script::is_hanzi;
use pinyin::ToPinyin;
use std::collections::HashMap;
use std::sync::OnceLock;

const MAX_COMPOUND_CHARS: usize = 4;

type PolyphoneMap = HashMap<&'static str, &'static [&'static str]>;

static POLYPHONE_LEXICON: OnceLock<PolyphoneMap> = OnceLock::new();

fn lexicon() -> &'static PolyphoneMap {
    POLYPHONE_LEXICON.get_or_init(|| {
        let mut m: PolyphoneMap = HashMap::with_capacity(180);

        // Required polyphone disambiguation compounds (Simplified + Traditional).
        m.insert("银行", &["yín", "háng"]);
        m.insert("銀行", &["yín", "háng"]);
        m.insert("银行卡", &["yín", "háng", "kǎ"]);
        m.insert("銀行卡", &["yín", "háng", "kǎ"]);
        m.insert("行业", &["háng", "yè"]);
        m.insert("行業", &["háng", "yè"]);
        m.insert("行列", &["háng", "liè"]);
        m.insert("行走", &["xíng", "zǒu"]);
        m.insert("旅行", &["lǚ", "xíng"]);
        m.insert("行为", &["xíng", "wéi"]);
        m.insert("行為", &["xíng", "wéi"]);
        m.insert("行动", &["xíng", "dòng"]);
        m.insert("行動", &["xíng", "dòng"]);
        m.insert("行人", &["xíng", "rén"]);

        m.insert("长城", &["cháng", "chéng"]);
        m.insert("長城", &["cháng", "chéng"]);
        m.insert("长度", &["cháng", "dù"]);
        m.insert("長度", &["cháng", "dù"]);
        m.insert("长久", &["cháng", "jiǔ"]);
        m.insert("長久", &["cháng", "jiǔ"]);
        m.insert("长夜", &["cháng", "yè"]);
        m.insert("長夜", &["cháng", "yè"]);
        m.insert("漫长", &["màn", "cháng"]);
        m.insert("漫長", &["màn", "cháng"]);
        m.insert("长大", &["zhǎng", "dà"]);
        m.insert("長大", &["zhǎng", "dà"]);
        m.insert("成长", &["chéng", "zhǎng"]);
        m.insert("成長", &["chéng", "zhǎng"]);
        m.insert("生长", &["shēng", "zhǎng"]);
        m.insert("生長", &["shēng", "zhǎng"]);
        m.insert("家长", &["jiā", "zhǎng"]);
        m.insert("家長", &["jiā", "zhǎng"]);

        m.insert("重庆", &["chóng", "qìng"]);
        m.insert("重慶", &["chóng", "qìng"]);
        m.insert("重新", &["chóng", "xīn"]);
        m.insert("重复", &["chóng", "fù"]);
        m.insert("重複", &["chóng", "fù"]);
        m.insert("重逢", &["chóng", "féng"]);
        m.insert("重要", &["zhòng", "yào"]);
        m.insert("沉重", &["chén", "zhòng"]);
        m.insert("珍重", &["zhēn", "zhòng"]);
        m.insert("重量", &["zhòng", "liàng"]);

        m.insert("音乐", &["yīn", "yuè"]);
        m.insert("音樂", &["yīn", "yuè"]);
        m.insert("乐器", &["yuè", "qì"]);
        m.insert("樂器", &["yuè", "qì"]);
        m.insert("乐队", &["yuè", "duì"]);
        m.insert("樂隊", &["yuè", "duì"]);
        m.insert("乐章", &["yuè", "zhāng"]);
        m.insert("樂章", &["yuè", "zhāng"]);
        m.insert("快乐", &["kuài", "lè"]);
        m.insert("快樂", &["kuài", "lè"]);
        m.insert("欢乐", &["huān", "lè"]);
        m.insert("歡樂", &["huān", "lè"]);
        m.insert("乐园", &["lè", "yuán"]);
        m.insert("樂園", &["lè", "yuán"]);

        m.insert("还是", &["hái", "shi"]);
        m.insert("還是", &["hái", "shi"]);
        m.insert("还有", &["hái", "yǒu"]);
        m.insert("還有", &["hái", "yǒu"]);
        m.insert("还要", &["hái", "yào"]);
        m.insert("還要", &["hái", "yào"]);
        m.insert("还好", &["hái", "hǎo"]);
        m.insert("還好", &["hái", "hǎo"]);
        m.insert("归还", &["guī", "huán"]);
        m.insert("歸還", &["guī", "huán"]);
        m.insert("偿还", &["cháng", "huán"]);

        // High-frequency lyric polyphones (Simplified & Traditional).
        m.insert("觉得", &["jué", "de"]);
        m.insert("覺得", &["jué", "de"]);
        m.insert("感觉", &["gǎn", "jué"]);
        m.insert("感覺", &["gǎn", "jué"]);
        m.insert("睡觉", &["shuì", "jiào"]);
        m.insert("睡覺", &["shuì", "jiào"]);
        m.insert("发觉", &["fā", "jué"]);

        m.insert("看着", &["kàn", "zhe"]);
        m.insert("看着你", &["kàn", "zhe", "nǐ"]);
        m.insert("笑着", &["xiào", "zhe"]);
        m.insert("牵着", &["qiān", "zhe"]);
        m.insert("牽著", &["qiān", "zhe"]);
        m.insert("跟着", &["gēn", "zhe"]);
        m.insert("跟着我", &["gēn", "zhe", "wǒ"]);
        m.insert("着迷", &["zháo", "mí"]);
        m.insert("着急", &["zháo", "jí"]);
        m.insert("睡着", &["shuì", "zháo"]);

        m.insert("因为", &["yīn", "wèi"]);
        m.insert("因為", &["yīn", "wèi"]);
        m.insert("为什么", &["wèi", "shén", "me"]);
        m.insert("為什麼", &["wèi", "shén", "me"]);
        m.insert("为了", &["wèi", "le"]);
        m.insert("為了", &["wèi", "le"]);
        m.insert("以为", &["yǐ", "wéi"]);
        m.insert("以為", &["yǐ", "wéi"]);
        m.insert("成为", &["chéng", "wéi"]);
        m.insert("成為", &["chéng", "wéi"]);

        m.insert("头发", &["tóu", "fa"]);
        m.insert("頭髮", &["tóu", "fa"]);
        m.insert("长发", &["cháng", "fà"]);
        m.insert("發現", &["fā", "xiàn"]);
        m.insert("发现", &["fā", "xiàn"]);
        m.insert("出发", &["chū", "fā"]);
        m.insert("出發", &["chū", "fā"]);

        m.insert("地方", &["dì", "fāng"]);
        m.insert("大地", &["dà", "dì"]);
        m.insert("地球", &["dì", "qiú"]);
        m.insert("慢慢地", &["màn", "màn", "de"]);
        m.insert("轻轻地", &["qīng", "qīng", "de"]);
        m.insert("輕輕地", &["qīng", "qīng", "de"]);

        m.insert("得到", &["dé", "dào"]);
        m.insert("记得", &["jì", "de"]);
        m.insert("記得", &["jì", "de"]);
        m.insert("舍不得", &["shě", "bu", "dé"]);
        m.insert("捨不得", &["shě", "bu", "dé"]);
        m.insert("不得不", &["bù", "dé", "bù"]);
        m.insert("变得", &["biàn", "de"]);
        m.insert("變得", &["biàn", "de"]);

        m.insert("了解", &["liǎo", "jiě"]);
        m.insert("不了", &["bù", "liǎo"]);
        m.insert("忘了", &["wàng", "le"]);
        m.insert("好了", &["hǎo", "le"]);
        m.insert("什么", &["shén", "me"]);
        m.insert("什麼", &["shén", "me"]);
        m.insert("怎么", &["zěn", "me"]);
        m.insert("怎麼", &["zěn", "me"]);
        m.insert("那么", &["nà", "me"]);
        m.insert("那麼", &["nà", "me"]);
        m.insert("这么", &["zhè", "me"]);

        m.insert("曾经", &["céng", "jīng"]);
        m.insert("曾經", &["céng", "jīng"]);
        m.insert("应该", &["yīng", "gāi"]);
        m.insert("應該", &["yīng", "gāi"]);
        m.insert("答应", &["dā", "ying"]);
        m.insert("答應", &["dā", "ying"]);
        m.insert("回应", &["huí", "yìng"]);
        m.insert("回應", &["huí", "yìng"]);

        m.insert("转身", &["zhuǎn", "shēn"]);
        m.insert("轉身", &["zhuǎn", "shēn"]);
        m.insert("转动", &["zhuàn", "dòng"]);
        m.insert("转圈", &["zhuàn", "quān"]);
        m.insert("干净", &["gān", "jìng"]);
        m.insert("乾淨", &["gān", "jìng"]);
        m.insert("干嘛", &["gàn", "má"]);
        m.insert("差不多", &["chà", "bu", "duō"]);
        m.insert("出差", &["chū", "chāi"]);
        m.insert("背影", &["bèi", "yǐng"]);
        m.insert("背包", &["bēi", "bāo"]);
        m.insert("相信", &["xiāng", "xìn"]);
        m.insert("相爱", &["xiāng", "ài"]);
        m.insert("相愛", &["xiāng", "ài"]);
        m.insert("相片", &["xiàng", "piàn"]);
        m.insert("朝夕", &["zhāo", "xī"]);
        m.insert("朝着", &["cháo", "zhe"]);
        m.insert("弹琴", &["tán", "qín"]);
        m.insert("彈琴", &["tán", "qín"]);
        m.insert("子弹", &["zǐ", "dàn"]);
        m.insert("难过", &["nán", "guò"]);
        m.insert("難過", &["nán", "guò"]);
        m.insert("灾难", &["zāi", "nàn"]);
        m.insert("方便", &["fāng", "biàn"]);
        m.insert("便宜", &["pián", "yi"]);
        m.insert("数字", &["shù", "zì"]);
        m.insert("数不清", &["shǔ", "bu", "qīng"]);
        m.insert("爱好", &["ài", "hào"]);
        m.insert("好奇", &["hào", "qí"]);
        m.insert("好听", &["hǎo", "tīng"]);
        m.insert("你好", &["nǐ", "hǎo"]);
        m.insert("长大后", &["zhǎng", "dà", "hòu"]);
        m.insert("长大了", &["zhǎng", "dà", "le"]);

        // Common 2-char lyric compounds for clean word-grouped spacing.
        for (word, py) in [
            ("世界", ["shì", "jiè"].as_slice()),
            ("时间", &["shí", "jiān"]),
            ("時間", &["shí", "jiān"]),
            ("天空", &["tiān", "kōng"]),
            ("回忆", &["huí", "yì"]),
            ("回憶", &["huí", "yì"]),
            ("永远", &["yǒng", "yuǎn"]),
            ("永遠", &["yǒng", "yuǎn"]),
            ("温柔", &["wēn", "róu"]),
            ("溫柔", &["wēn", "róu"]),
            ("幸福", &["xìng", "fú"]),
            ("梦想", &["mèng", "xiǎng"]),
            ("夢想", &["mèng", "xiǎng"]),
            ("喜欢", &["xǐ", "huan"]),
            ("喜歡", &["xǐ", "huan"]),
            ("我们", &["wǒ", "men"]),
            ("我們", &["wǒ", "men"]),
            ("你们", &["nǐ", "men"]),
            ("你們", &["nǐ", "men"]),
            ("他们", &["tā", "men"]),
            ("他們", &["tā", "men"]),
            ("没有", &["méi", "yǒu"]),
            ("沒有", &["méi", "yǒu"]),
            ("已经", &["yǐ", "jīng"]),
            ("已經", &["yǐ", "jīng"]),
            ("再见", &["zài", "jiàn"]),
            ("再見", &["zài", "jiàn"]),
            ("晴天", &["qíng", "tiān"]),
            ("微风", &["wēi", "fēng"]),
            ("微風", &["wēi", "fēng"]),
            ("星空", &["xīng", "kōng"]),
            ("月光", &["yuè", "guāng"]),
            ("眼泪", &["yǎn", "lèi"]),
            ("眼淚", &["yǎn", "lèi"]),
            ("微笑", &["wēi", "xiào"]),
            ("心跳", &["xīn", "tiào"]),
            ("孤独", &["gū", "dú"]),
            ("孤獨", &["gū", "dú"]),
            ("城市", &["chéng", "shì"]),
            ("夜晚", &["yè", "wǎn"]),
            ("阳光", &["yáng", "guāng"]),
            ("陽光", &["yáng", "guāng"]),
            ("雨天", &["yǔ", "tiān"]),
            ("爱情", &["ài", "qíng"]),
            ("愛情", &["ài", "qíng"]),
            ("青春", &["qīng", "chūn"]),
            ("自由", &["zì", "yóu"]),
            ("未来", &["wèi", "lái"]),
            ("未來", &["wèi", "lái"]),
            ("现在", &["xiàn", "zài"]),
            ("現在", &["xiàn", "zài"]),
            ("故事", &["gù", "shi"]),
            ("朋友", &["péng", "you"]),
            ("春天", &["chūn", "tiān"]),
            ("夏天", &["xià", "tiān"]),
            ("秋天", &["qiū", "tiān"]),
            ("冬天", &["dōng", "tiān"]),
        ] {
            m.insert(word, py);
        }

        m
    })
}

fn segment_hanzi_run(run: &str) -> Vec<(String, Vec<&'static str>)> {
    let lex = lexicon();
    let char_bounds: Vec<(usize, char)> = run.char_indices().collect();
    let mut out = Vec::new();
    let mut i = 0usize;

    while i < char_bounds.len() {
        let start_byte = char_bounds[i].0;
        let max_len = (char_bounds.len() - i).min(MAX_COMPOUND_CHARS);
        let mut matched: Option<(usize, &'static [&'static str])> = None;

        for len in (2..=max_len).rev() {
            let end_byte = if i + len < char_bounds.len() {
                char_bounds[i + len].0
            } else {
                run.len()
            };
            let candidate = &run[start_byte..end_byte];
            if let Some(&syllables) = lex.get(candidate) {
                if syllables.len() == len {
                    matched = Some((len, syllables));
                    break;
                }
            }
        }

        if let Some((len, syllables)) = matched {
            out.push((syllables.join(""), syllables.to_vec()));
            i += len;
        } else {
            let ch = char_bounds[i].1;
            if let Some(p) = ch.to_pinyin() {
                let syl = p.with_tone();
                out.push((syl.to_string(), vec![syl]));
            } else {
                out.push((ch.to_string(), Vec::new()));
            }
            i += 1;
        }
    }

    out
}

/// Converts a Chinese lyric line (Simplified or Traditional) into space-separated word pinyin
/// with tone marks (without tone sandhi: `不` -> `bù`, `一` -> `yī`).
pub fn transliterate_chinese_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len() * 2);
    let mut chars = line.char_indices().peekable();

    while let Some(&(start_byte, ch)) = chars.peek() {
        if is_hanzi(ch) {
            let mut end_byte = start_byte + ch.len_utf8();
            chars.next();
            while let Some(&(nb, nch)) = chars.peek() {
                if is_hanzi(nch) {
                    end_byte = nb + nch.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            let run = &line[start_byte..end_byte];
            for (word_py, _) in segment_hanzi_run(run) {
                push_spaced_token(&mut out, &word_py);
            }
        } else if ch.is_whitespace() {
            chars.next();
        } else if ch.is_ascii_alphanumeric() {
            let mut end_byte = start_byte + ch.len_utf8();
            chars.next();
            while let Some(&(nb, nch)) = chars.peek() {
                if nch.is_ascii_alphanumeric() || nch == '\'' || nch == '-' {
                    end_byte = nb + nch.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            push_spaced_token(&mut out, &line[start_byte..end_byte]);
        } else {
            // Preserve punctuation cleanly without inserting a leading space.
            out.push(ch);
            chars.next();
        }
    }

    out.trim().to_string()
}

/// Translates `line` and aligns per-word pinyin tokens for karaoke/word-synced highlighting.
pub fn map_chinese_words(line: &str, word_texts: &[&str]) -> (String, Vec<Option<String>>) {
    let line_roman = transliterate_chinese_line(line);

    let mut per_char_syllables: Vec<&'static str> = Vec::new();
    let mut idx = 0usize;
    while idx < line.len() {
        let rest = &line[idx..];
        let Some(first_ch) = rest.chars().next() else {
            break;
        };
        if is_hanzi(first_ch) {
            let mut run_len = first_ch.len_utf8();
            for ch in rest[run_len..].chars() {
                if is_hanzi(ch) {
                    run_len += ch.len_utf8();
                } else {
                    break;
                }
            }
            for (_, syls) in segment_hanzi_run(&rest[..run_len]) {
                per_char_syllables.extend(syls);
            }
            idx += run_len;
        } else {
            idx += first_ch.len_utf8();
        }
    }

    let mut syl_cursor = 0usize;
    let mut mapped = Vec::with_capacity(word_texts.len());

    for &tok in word_texts {
        let hanzi_count = tok.chars().filter(|&c| is_hanzi(c)).count();
        if hanzi_count > 0 {
            if syl_cursor + hanzi_count <= per_char_syllables.len() {
                let joined = per_char_syllables[syl_cursor..syl_cursor + hanzi_count].join("");
                syl_cursor += hanzi_count;
                mapped.push(Some(joined));
            } else {
                let fallback = transliterate_chinese_line(tok);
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

fn push_spaced_token(out: &mut String, token: &str) {
    if token.is_empty() {
        return;
    }
    if let Some(last) = out.chars().next_back() {
        if !last.is_whitespace() && !suppresses_following_space(last) {
            out.push(' ');
        }
    }
    out.push_str(token);
}

fn suppresses_following_space(ch: char) -> bool {
    matches!(
        ch,
        '(' | '[' | '{' | '（' | '【' | '「' | '《' | '“' | '‘' | '，' | '、' | '；' | '：' | '。'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_all_required_polyphone_test_cases() {
        let cases = [
            ("银行", "yínháng"),
            ("行走", "xíngzǒu"),
            ("长城", "chángchéng"),
            ("长大", "zhǎngdà"),
            ("重庆", "chóngqìng"),
            ("重要", "zhòngyào"),
            ("音乐", "yīnyuè"),
            ("快乐", "kuàilè"),
            ("还是", "háishi"),
        ];
        for (input, expected) in cases {
            assert_eq!(transliterate_chinese_line(input), expected, "input={input}");
        }
    }

    #[test]
    fn supports_traditional_chinese_no_tone_sandhi_and_punctuation() {
        assert_eq!(
            transliterate_chinese_line("銀行與音樂，快樂還是長城！"),
            "yínháng yǔ yīnyuè，kuàilè háishi chángchéng！"
        );
        assert_eq!(transliterate_chinese_line("不一定"), "bù yī dìng");
    }

    #[test]
    fn maps_disambiguated_pinyin_to_split_word_tokens() {
        let (line, words) = map_chinese_words("我们去银行", &["我", "们", "去", "银", "行"]);
        assert_eq!(line, "wǒmen qù yínháng");
        assert_eq!(
            words,
            vec![
                Some("wǒ".to_string()),
                Some("men".to_string()),
                Some("qù".to_string()),
                Some("yín".to_string()),
                Some("háng".to_string()),
            ]
        );
    }
}
