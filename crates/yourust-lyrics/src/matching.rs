//! Track title/artist normalization and fuzzy candidate scoring.

use crate::model::TrackQuery;

/// Variant keywords extracted from a title or album tag so live/remix mismatches are caught.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VariantFlags {
    pub is_live: bool,
    pub is_remix: bool,
    pub is_acoustic: bool,
    pub is_instrumental: bool,
}

/// Metadata summary of a candidate returned by a lyrics provider.
#[derive(Debug, Clone, Copy)]
pub struct MatchCandidate<'a> {
    pub title: &'a str,
    pub artist: &'a str,
    pub duration_secs: Option<u32>,
    pub has_synced: bool,
}

/// Evaluation result returned by [`score_candidate`].
#[derive(Debug, Clone, Copy)]
pub struct MatchScore {
    pub total: f64,
    pub title_sim: f64,
    pub artist_sim: f64,
    pub duration_diff_secs: Option<u32>,
    pub accepted: bool,
}

/// Detects variant markers (`live`, `remix`, `acoustic`, `instrumental`) in raw metadata text.
pub fn detect_variant_tags(raw: &str) -> VariantFlags {
    let lower = normalize_unicode_punct(raw).to_lowercase();
    VariantFlags {
        is_live: contains_word_marker(&lower, "live"),
        is_remix: contains_word_marker(&lower, "remix")
            || contains_word_marker(&lower, "club mix")
            || contains_word_marker(&lower, "dj mix"),
        is_acoustic: contains_word_marker(&lower, "acoustic"),
        is_instrumental: contains_word_marker(&lower, "instrumental")
            || contains_word_marker(&lower, "inst"),
    }
}

/// Normalizes a track title by stripping `(Remastered)`, `feat.`, `(Official Audio)`, punctuation, and extra spaces.
pub fn normalize_title(raw: &str) -> String {
    let unified = normalize_unicode_punct(raw);
    let mut stripped = strip_noise_brackets(&unified);
    stripped = strip_trailing_dash_noise(&stripped);
    stripped = strip_inline_featuring(&stripped);
    collapse_alnum_words(&stripped)
}

/// Normalizes an artist display name (strips YouTube Music `" - Topic"`, punctuation, extra spaces).
pub fn normalize_artist(raw: &str) -> String {
    let unified = normalize_unicode_punct(raw);
    let trimmed = unified.trim();
    let without_topic = if let Some(prefix) = trimmed.strip_suffix(" - Topic") {
        prefix
    } else if let Some(prefix) = trimmed.strip_suffix(" - topic") {
        prefix
    } else {
        trimmed
    };
    collapse_alnum_words(without_topic)
}

/// Computes normalized Jaro-Winkler similarity (`0.0..=1.0`) over Unicode scalar values.
pub fn jaro_winkler(a: &str, b: &str) -> f64 {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    if a_chars.is_empty() && b_chars.is_empty() {
        return 1.0;
    }
    if a_chars.is_empty() || b_chars.is_empty() {
        return 0.0;
    }
    if a_chars == b_chars {
        return 1.0;
    }

    let max_len = a_chars.len().max(b_chars.len());
    let match_dist = (max_len / 2).saturating_sub(1);

    let mut a_matched = vec![false; a_chars.len()];
    let mut b_matched = vec![false; b_chars.len()];
    let mut matches = 0usize;

    for (i, &ac) in a_chars.iter().enumerate() {
        let start = i.saturating_sub(match_dist);
        let end = (i + match_dist + 1).min(b_chars.len());
        for j in start..end {
            if !b_matched[j] && b_chars[j] == ac {
                a_matched[i] = true;
                b_matched[j] = true;
                matches += 1;
                break;
            }
        }
    }

    if matches == 0 {
        return 0.0;
    }

    let mut transpositions = 0usize;
    let mut k = 0usize;
    for (i, &matched) in a_matched.iter().enumerate() {
        if !matched {
            continue;
        }
        while !b_matched[k] {
            k += 1;
        }
        if a_chars[i] != b_chars[k] {
            transpositions += 1;
        }
        k += 1;
    }

    let m = matches as f64;
    let t = (transpositions / 2) as f64;
    let jaro = ((m / a_chars.len() as f64) + (m / b_chars.len() as f64) + ((m - t) / m)) / 3.0;

    let mut prefix = 0usize;
    for (&ac, &bc) in a_chars.iter().zip(b_chars.iter()).take(4) {
        if ac == bc {
            prefix += 1;
        } else {
            break;
        }
    }

    jaro + (prefix as f64 * 0.1 * (1.0 - jaro))
}

/// Computes `1.0 - edit_distance / max_len` over Unicode characters.
pub fn normalized_levenshtein(a: &str, b: &str) -> f64 {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let max_len = a_chars.len().max(b_chars.len());
    if max_len == 0 {
        return 1.0;
    }

    let mut prev: Vec<usize> = (0..=b_chars.len()).collect();
    let mut curr = vec![0usize; b_chars.len() + 1];

    for (i, &ac) in a_chars.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &bc) in b_chars.iter().enumerate() {
            let cost = usize::from(ac != bc);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }

    1.0 - (prev[b_chars.len()] as f64 / max_len as f64)
}

/// Combined fuzzy similarity score between two already-normalized strings.
pub fn string_similarity(a: &str, b: &str) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    if a == b {
        return 1.0;
    }
    jaro_winkler(a, b).max(normalized_levenshtein(a, b))
}

/// Evaluates how well a provider candidate matches `query`, enforcing duration and variant rules.
pub fn score_candidate(query: &TrackQuery, cand: &MatchCandidate<'_>) -> MatchScore {
    let q_title = normalize_title(&query.title);
    let c_title = normalize_title(cand.title);
    let title_sim = string_similarity(&q_title, &c_title);

    let artist_sim = artist_similarity(&query.artist, cand.artist);

    let q_flags = detect_variant_tags(&query.title);
    let c_flags = detect_variant_tags(cand.title);
    let variant_mismatch = q_flags.is_live != c_flags.is_live
        || q_flags.is_remix != c_flags.is_remix
        || q_flags.is_acoustic != c_flags.is_acoustic
        || q_flags.is_instrumental != c_flags.is_instrumental;

    let duration_diff_secs = match (query.duration_secs, cand.duration_secs) {
        (Some(qd), Some(cd)) => Some(qd.abs_diff(cd)),
        _ => None,
    };

    let (duration_bonus, duration_ok) = match duration_diff_secs {
        Some(diff) if diff <= 2 => (0.15, true),
        Some(3) => (0.08, true),
        Some(diff) if diff <= 6 => (-0.08, true),
        Some(_) => (-0.50, false),
        None => (0.0, true),
    };

    let cross_script_artist = shares_no_script(&query.artist, cand.artist);
    let artist_ok = artist_sim >= 0.55
        || (cross_script_artist && title_sim >= 0.88 && duration_diff_secs.is_some_and(|d| d <= 2));

    let title_ok = title_sim >= 0.72;
    let variant_ok = !variant_mismatch;

    let accepted = title_ok && artist_ok && duration_ok && variant_ok;
    let synced_bonus = if cand.has_synced { 0.05 } else { 0.0 };
    let variant_penalty = if variant_mismatch { -0.45 } else { 0.0 };

    let total =
        (title_sim * 0.55) + (artist_sim * 0.30) + duration_bonus + synced_bonus + variant_penalty;

    MatchScore {
        total,
        title_sim,
        artist_sim,
        duration_diff_secs,
        accepted,
    }
}

fn artist_similarity(query_artist: &str, cand_artist: &str) -> f64 {
    let q_norm = normalize_artist(query_artist);
    let c_norm = normalize_artist(cand_artist);
    let mut best = string_similarity(&q_norm, &c_norm);

    let q_parts = split_artist_parts(query_artist);
    let c_parts = split_artist_parts(cand_artist);
    for qp in &q_parts {
        for cp in &c_parts {
            let sim = string_similarity(qp, cp);
            if sim > best {
                best = sim;
            }
        }
    }
    best
}

fn split_artist_parts(raw: &str) -> Vec<String> {
    let unified = normalize_unicode_punct(raw);
    let mut parts = Vec::new();
    let lower = unified.to_lowercase();
    let replaced = lower
        .replace(" feat. ", "\n")
        .replace(" ft. ", "\n")
        .replace(" featuring ", "\n")
        .replace(" & ", "\n")
        .replace(" x ", "\n")
        .replace('×', "\n")
        .replace([',', '/', '(', ')', '[', ']'], "\n");

    for chunk in replaced.lines() {
        let norm = normalize_artist(chunk);
        if !norm.is_empty() {
            parts.push(norm);
        }
    }
    parts
}

fn detect_script_buckets(s: &str) -> (bool, bool, bool) {
    let mut has_latin = false;
    let mut has_hangul = false;
    let mut has_cjk = false;
    for ch in s.chars() {
        if ch.is_ascii_alphabetic()
            || ('\u{00C0}'..='\u{024F}').contains(&ch)
            || ('\u{1E00}'..='\u{1EFF}').contains(&ch)
        {
            has_latin = true;
        } else if ('\u{AC00}'..='\u{D7AF}').contains(&ch) || ('\u{1100}'..='\u{11FF}').contains(&ch)
        {
            has_hangul = true;
        } else if ('\u{4E00}'..='\u{9FFF}').contains(&ch)
            || ('\u{3400}'..='\u{4DBF}').contains(&ch)
            || ('\u{3040}'..='\u{30FF}').contains(&ch)
        {
            has_cjk = true;
        }
    }
    (has_latin, has_hangul, has_cjk)
}

fn shares_no_script(a: &str, b: &str) -> bool {
    let (al, ah, ac) = detect_script_buckets(a);
    let (bl, bh, bc) = detect_script_buckets(b);
    let a_any = al || ah || ac;
    let b_any = bl || bh || bc;
    a_any && b_any && !((al && bl) || (ah && bh) || (ac && bc))
}

fn normalize_unicode_punct(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '（' => out.push('('),
            '）' => out.push(')'),
            '【' | '［' => out.push('['),
            '】' | '］' => out.push(']'),
            '’' | '‘' => out.push('\''),
            '“' | '”' => out.push('"'),
            '–' | '—' | '−' => out.push('-'),
            _ => out.push(ch),
        }
    }
    out
}

fn strip_noise_brackets(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<(usize, char)> = input.char_indices().collect();
    let mut idx = 0usize;

    while idx < chars.len() {
        let (byte_pos, ch) = chars[idx];
        if ch == '(' || ch == '[' {
            let close = if ch == '(' { ')' } else { ']' };
            if let Some(rel_end) = chars[idx + 1..].iter().position(|(_, c)| *c == close) {
                let end_idx = idx + 1 + rel_end;
                let end_byte = chars[end_idx].0 + close.len_utf8();
                let inner = &input[byte_pos + ch.len_utf8()..chars[end_idx].0];
                if is_noise_segment(inner) {
                    idx = end_idx + 1;
                    continue;
                }
                out.push_str(&input[byte_pos..end_byte]);
                idx = end_idx + 1;
                continue;
            }
        }
        out.push(ch);
        idx += 1;
    }

    out
}

fn strip_trailing_dash_noise(input: &str) -> String {
    let mut cur = input.trim().to_string();
    loop {
        if let Some(pos) = cur.rfind(" - ") {
            let tail = cur[pos + 3..].trim();
            if is_noise_segment(tail) {
                cur.truncate(pos);
                cur = cur.trim().to_string();
                continue;
            }
        }
        break;
    }
    cur
}

fn strip_inline_featuring(input: &str) -> String {
    let lower = input.to_lowercase();
    for marker in [" feat. ", " ft. ", " featuring ", " feat "] {
        if let Some(pos) = lower.find(marker) {
            return input[..pos].trim().to_string();
        }
    }
    input.to_string()
}

fn is_noise_segment(seg: &str) -> bool {
    let lower = seg.trim().to_lowercase();
    if lower.is_empty() {
        return true;
    }
    const NOISE_KEYWORDS: [&str; 22] = [
        "remaster",
        "official audio",
        "official video",
        "official music video",
        "official lyric video",
        "lyric video",
        "lyrics",
        "music video",
        "audio",
        "feat.",
        "ft.",
        "featuring",
        "with ",
        "single version",
        "album version",
        "radio edit",
        "explicit",
        "clean",
        "hd",
        "hq",
        "mono",
        "stereo",
    ];
    if NOISE_KEYWORDS.iter().any(|kw| lower.contains(kw)) {
        return true;
    }
    lower == "mv" || lower == "official"
}

fn contains_word_marker(lower: &str, marker: &str) -> bool {
    let mut search_from = 0usize;
    while let Some(rel) = lower[search_from..].find(marker) {
        let start = search_from + rel;
        let end = start + marker.len();
        let before_ok = lower[..start]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric());
        let after_ok = lower[end..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric());
        if before_ok && after_ok {
            return true;
        }
        search_from = end;
    }
    false
}

fn collapse_alnum_words(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut pending_space = false;
    for ch in raw.chars() {
        if ch.is_alphanumeric() {
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
            pending_space = false;
        } else if !out.is_empty() {
            pending_space = true;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_remastered_feat_and_official_audio_titles() {
        assert_eq!(
            normalize_title("Blinding Lights (Official Audio) - 2020 Remastered"),
            "blinding lights"
        );
        assert_eq!(normalize_title("Kill Bill (feat. Doja Cat)"), "kill bill");
        assert_eq!(
            normalize_title("Bohemian Rhapsody - Remastered 2011"),
            "bohemian rhapsody"
        );
        assert_eq!(
            normalize_title("All The Stars feat. SZA [Official Music Video]"),
            "all the stars"
        );
    }

    #[test]
    fn matches_remastered_and_feat_and_rejects_large_duration_mismatch() {
        let query = TrackQuery {
            title: "All The Stars (feat. SZA) [Official Audio]".to_string(),
            artist: "Kendrick Lamar, SZA - Topic".to_string(),
            album: None,
            duration_secs: Some(232),
            track_id: None,
        };

        let good = MatchCandidate {
            title: "All the Stars (2023 Remastered)",
            artist: "Kendrick Lamar",
            duration_secs: Some(234),
            has_synced: true,
        };
        let good_score = score_candidate(&query, &good);
        assert!(good_score.accepted);
        assert_eq!(good_score.duration_diff_secs, Some(2));

        let live_wrong = MatchCandidate {
            title: "All the Stars (Live at Coachella)",
            artist: "Kendrick Lamar",
            duration_secs: Some(265),
            has_synced: true,
        };
        let live_score = score_candidate(&query, &live_wrong);
        assert!(!live_score.accepted);
    }

    #[test]
    fn handles_cross_script_korean_and_chinese_artist_spellings() {
        let ko_query = TrackQuery {
            title: "Celebrity".to_string(),
            artist: "IU".to_string(),
            album: None,
            duration_secs: Some(195),
            track_id: None,
        };
        let ko_cand = MatchCandidate {
            title: "Celebrity",
            artist: "아이유",
            duration_secs: Some(196),
            has_synced: true,
        };
        assert!(score_candidate(&ko_query, &ko_cand).accepted);

        let zh_query = TrackQuery {
            title: "晴天 (Official Audio)".to_string(),
            artist: "Jay Chou".to_string(),
            album: None,
            duration_secs: Some(269),
            track_id: None,
        };
        let zh_cand = MatchCandidate {
            title: "晴天",
            artist: "周杰伦",
            duration_secs: Some(269),
            has_synced: true,
        };
        assert!(score_candidate(&zh_query, &zh_cand).accepted);

        // Wrong song title should still fail even with cross-script grace.
        let wrong_title = MatchCandidate {
            title: "稻香",
            artist: "周杰伦",
            duration_secs: Some(269),
            has_synced: true,
        };
        assert!(!score_candidate(&zh_query, &wrong_title).accepted);
    }
}
