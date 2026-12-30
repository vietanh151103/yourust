//! Track query building and similarity scoring between Spotify tracks and YouTube Music results.

use unicode_normalization::UnicodeNormalization;

use super::spotify::Track as SpTrack;
use crate::model::Track as YtTrack;

const VARIANT_KEYWORDS: &[&str] = &[
    "remix",
    "edit",
    "mix",
    "live",
    "karaoke",
    "instrumental",
    "cover",
    "sped up",
    "slowed",
    "acoustic",
    "version",
    "made famous",
    "originally performed",
    "in the style of",
    "tribute",
    "tv size",
];

/// Returns search queries ordered from most natural (`<plain title> <primary artist>`) to full metadata.
pub(crate) fn build_queries(song: &SpTrack) -> Vec<String> {
    let primary_artist = song.artists.first().map(String::as_str).unwrap_or_default();
    let short_query = format!("{} {primary_artist}", strip_title_suffixes(&song.name))
        .trim()
        .to_owned();
    let mut queries = vec![short_query];
    let full_query = format!("{} {}", song.name, song.artists.join(" "))
        .trim()
        .to_owned();
    if !full_query.is_empty() && !queries.contains(&full_query) {
        queries.push(full_query);
    }
    queries
}

/// Picks the highest-scoring candidate (ties prefer earlier entries) and reports whether it is a sure match.
pub(crate) fn pick_best_match(candidates: &[YtTrack], song: &SpTrack) -> Option<(YtTrack, bool)> {
    let winner = candidates
        .iter()
        .rev()
        .max_by_key(|cand| score_candidate(cand, song))?;
    Some((winner.clone(), is_confident_match(winner, song)))
}

/// Evaluates whether `candidate` is unambiguously the same recording as `song`.
pub(crate) fn is_confident_match(candidate: &YtTrack, song: &SpTrack) -> bool {
    if title_match_points(candidate, song) == 0 || has_incompatible_duration(candidate, song) {
        return false;
    }
    if has_unwanted_variant(candidate, song) {
        return false;
    }
    let close_duration = duration_diff_secs(candidate, song).is_some_and(|d| d <= 3);
    artist_matches(candidate, song) || (close_duration && scripts_differ(candidate, song))
}

/// Scores a candidate against a Spotify track for ordering and tie-breaking.
pub(crate) fn score_candidate(candidate: &YtTrack, song: &SpTrack) -> i32 {
    let title_pts = title_match_points(candidate, song);
    let mut total = title_pts;

    for (idx, artist) in song.artists.iter().enumerate() {
        if single_artist_matches(candidate, artist) {
            total += if idx == 0 { 3 } else { 1 };
        }
    }

    total += match duration_diff_secs(candidate, song) {
        Some(0..=3) if title_pts > 0 => 3,
        Some(4..=10) if title_pts > 0 => 1,
        _ if has_incompatible_duration(candidate, song) => -3,
        _ => 0,
    };

    if has_unwanted_variant(candidate, song) {
        total -= 4;
    }

    total
}

fn title_match_points(candidate: &YtTrack, song: &SpTrack) -> i32 {
    let expected = canonical_title(&song.name);
    if expected.is_empty() {
        return 0;
    }
    std::iter::once(candidate.title.as_str())
        .chain(candidate.title.split(" - "))
        .map(canonical_title)
        .map(|got| {
            if got.is_empty() {
                0
            } else if got == expected {
                4
            } else if within_typo_budget(&expected, &got) {
                3
            } else if expected.contains(&got) || got.contains(&expected) {
                2
            } else {
                0
            }
        })
        .max()
        .unwrap_or(0)
}

fn has_unwanted_variant(candidate: &YtTrack, song: &SpTrack) -> bool {
    let want_lower = song.name.to_lowercase();
    let got_lower = candidate.title.to_lowercase();
    VARIANT_KEYWORDS
        .iter()
        .any(|kw| got_lower.contains(kw) && !want_lower.contains(kw))
}

fn artist_matches(candidate: &YtTrack, song: &SpTrack) -> bool {
    song.artists
        .iter()
        .any(|artist| single_artist_matches(candidate, artist))
}

fn single_artist_matches(candidate: &YtTrack, expected_artist: &str) -> bool {
    let clean = |raw: &str| {
        let trimmed = raw.trim();
        let stripped = trimmed
            .get(..4)
            .filter(|prefix| prefix.eq_ignore_ascii_case("the "))
            .map_or(trimmed, |_| &trimmed[4..]);
        fold_alnum(stripped)
    };
    let want = clean(expected_artist);
    if want.is_empty() {
        return false;
    }
    let cand_line = fold_alnum(&candidate.artist_line());
    if cand_line.contains(&want) {
        return true;
    }
    let split_members: Vec<String> = expected_artist
        .split(" & ")
        .flat_map(|p| p.split(" and "))
        .flat_map(|p| p.split(", "))
        .map(clean)
        .collect();

    candidate.artists.iter().any(|found| {
        let got = clean(&found.name);
        within_typo_budget(&want, &got) || (split_members.len() > 1 && split_members.contains(&got))
    })
}

fn scripts_differ(candidate: &YtTrack, song: &SpTrack) -> bool {
    let has_ascii = |s: &str| s.chars().any(|c| c.is_ascii_alphabetic());
    has_ascii(&song.artist_line()) != has_ascii(&candidate.artist_line())
}

fn duration_diff_secs(candidate: &YtTrack, song: &SpTrack) -> Option<u32> {
    Some(candidate.duration?.abs_diff(song.duration?))
}

fn has_incompatible_duration(candidate: &YtTrack, song: &SpTrack) -> bool {
    let tolerance = 30.max(song.duration.unwrap_or(0) / 5);
    duration_diff_secs(candidate, song).is_some_and(|diff| diff > tolerance)
}

fn strip_title_suffixes(raw: &str) -> &str {
    let trimmed = raw.trim();
    let offset = if trimmed.starts_with(['(', '[']) {
        trimmed.find([')', ']']).map_or(trimmed.len(), |i| i + 1)
    } else {
        0
    };
    let rest = &trimmed[offset..];
    let cut = rest
        .find(['(', '['])
        .into_iter()
        .chain(rest.find(" - "))
        .min()
        .map_or(trimmed.len(), |i| offset + i);
    match trimmed[..cut].trim() {
        "" => trimmed,
        cleaned => cleaned,
    }
}

fn canonical_title(raw: &str) -> String {
    fold_alnum(strip_title_suffixes(raw))
}

fn fold_alnum(raw: &str) -> String {
    raw.replace('&', "and")
        .nfkd()
        .filter(|c| !('\u{0300}'..='\u{036f}').contains(c) && c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Allows roughly 1 edit per 7 characters for strings of length >= 6.
fn within_typo_budget(a: &str, b: &str) -> bool {
    let left: Vec<char> = a.chars().collect();
    let right: Vec<char> = b.chars().collect();
    let min_len = left.len().min(right.len());
    let max_len = left.len().max(right.len());
    if min_len < 6 || left.len().abs_diff(right.len()) * 7 > max_len {
        return false;
    }
    let mut dp: Vec<usize> = (0..=right.len()).collect();
    for (i, &ca) in left.iter().enumerate() {
        let mut prev_diag = dp[0];
        dp[0] = i + 1;
        for (j, &cb) in right.iter().enumerate() {
            let cost = usize::from(ca != cb);
            let next = (prev_diag + cost).min(dp[j] + 1).min(dp[j + 1] + 1);
            prev_diag = dp[j + 1];
            dp[j + 1] = next;
        }
    }
    dp[right.len()] * 7 <= max_len
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Link;

    fn sp_track(name: &str, artist: &str, dur: Option<u32>) -> SpTrack {
        SpTrack {
            name: name.into(),
            artists: vec![artist.into()],
            local: false,
            art: None,
            duration: dur,
            uri: None,
        }
    }

    fn yt_track(id: &str, title: &str, artist: &str, dur: Option<u32>) -> YtTrack {
        YtTrack {
            id: id.into(),
            title: title.into(),
            artists: vec![Link {
                name: artist.into(),
                id: None,
            }],
            duration: dur,
            ..Default::default()
        }
    }

    #[test]
    fn queries_strip_featured_suffixes_first() {
        let song = SpTrack {
            name: "Midnight (feat. Guest) - Remastered".into(),
            artists: vec!["Main Artist".into(), "Guest".into()],
            local: false,
            art: None,
            duration: Some(210),
            uri: None,
        };
        let qs = build_queries(&song);
        assert_eq!(qs[0], "Midnight Main Artist");
        assert_eq!(qs.len(), 2);
    }

    #[test]
    fn scorer_prefers_exact_original_and_rejects_remix_or_wrong_length() {
        let sp = sp_track("Blinding Lights", "The Weeknd", Some(200));
        let exact = yt_track("id1", "Blinding Lights", "Weeknd", Some(201));
        let remix = yt_track("id2", "Blinding Lights (Remix)", "The Weeknd", Some(200));
        let extended = yt_track("id3", "Blinding Lights", "The Weeknd", Some(320));

        assert!(is_confident_match(&exact, &sp));
        assert!(!is_confident_match(&remix, &sp));
        assert!(!is_confident_match(&extended, &sp));
        assert!(score_candidate(&exact, &sp) > score_candidate(&remix, &sp));
        assert!(score_candidate(&exact, &sp) > score_candidate(&extended, &sp));

        let (best, sure) = pick_best_match(&[remix, extended, exact], &sp).expect("winner");
        assert_eq!(best.id, "id1");
        assert!(sure);
    }

    #[test]
    fn cross_script_artist_matches_when_title_and_duration_agree() {
        let sp = sp_track("Hatsukoi", "Junko Yagami", Some(240));
        let yt = yt_track("jp1", "はつこい - Hatsukoi", "八神純子", Some(242));
        assert!(is_confident_match(&yt, &sp));
    }
}
