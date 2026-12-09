//! Core domain types, traits, and errors for YouRust synchronized lyrics.

use crate::matching::{normalize_artist, normalize_title};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Animation preset for lyrics display and background rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LyricEffectPreset {
    #[default]
    Full,
    Light,
    Off,
}

/// Visibility toggles for the three lyric layers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LyricLayers {
    pub show_original: bool,
    pub show_translit: bool,
    pub show_translation: bool,
}

impl Default for LyricLayers {
    fn default() -> Self {
        Self {
            show_original: true,
            show_translit: true,
            show_translation: true,
        }
    }
}

/// Timing granularity of a parsed [`LyricsDocument`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LyricFormat {
    #[default]
    Plain,
    LineSynced,
    WordSynced,
}

/// Single word or syllable segment inside a timed [`LyricLine`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricWord {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
    pub roman: Option<String>,
}

/// Single line of lyrics with optional word timings, transliteration, and translation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricLine {
    pub start_ms: u64,
    pub end_ms: Option<u64>,
    pub text: String,
    pub words: Vec<LyricWord>,
    pub roman: Option<String>,
    pub translation: Option<String>,
}

/// Complete lyric payload returned by a [`LyricsProvider`] or disk cache.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricsDocument {
    pub provider: String,
    pub format: LyricFormat,
    pub lines: Vec<LyricLine>,
    pub offset_ms: i64,
    pub matched_title: Option<String>,
    pub matched_artist: Option<String>,
    pub duration_secs: Option<u32>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub attribution: Option<String>,
}

impl LyricsDocument {
    /// Returns the index of the active lyric line at `position_ms`, accounting for `offset_ms`.
    pub fn active_line_index(&self, position_ms: u64) -> Option<usize> {
        if self.format == LyricFormat::Plain || self.lines.is_empty() {
            return None;
        }
        let effective_ms = self.effective_position_ms(position_ms);
        let idx = self
            .lines
            .partition_point(|line| line.start_ms <= effective_ms);
        idx.checked_sub(1)
    }

    /// Returns the index of the active word inside `line_idx` at `position_ms`, if word-synced.
    pub fn active_word_index(&self, line_idx: usize, position_ms: u64) -> Option<usize> {
        let line = self.lines.get(line_idx)?;
        if line.words.is_empty() {
            return None;
        }
        let effective_ms = self.effective_position_ms(position_ms);
        let idx = line
            .words
            .partition_point(|word| word.start_ms <= effective_ms)
            .checked_sub(1)?;
        let word = &line.words[idx];
        if word.end_ms > word.start_ms && effective_ms > word.end_ms {
            return None;
        }
        Some(idx)
    }

    fn effective_position_ms(&self, position_ms: u64) -> u64 {
        let clamped_pos = i64::try_from(position_ms).unwrap_or(i64::MAX);
        let shifted = clamped_pos.saturating_add(self.offset_ms);
        if shifted <= 0 {
            0
        } else {
            shifted as u64
        }
    }
}

/// Normalized track lookup query passed to lyric providers and disk cache.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TrackQuery {
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration_secs: Option<u32>,
    #[serde(default)]
    pub track_id: Option<String>,
}

impl TrackQuery {
    /// Stable 64-bit FNV-1a cache key derived from normalized title, artist, and duration.
    pub fn cache_key(&self) -> String {
        let norm_title = normalize_title(&self.title);
        let norm_artist = normalize_artist(&self.artist);
        let dur_str = self
            .duration_secs
            .map(|d| d.to_string())
            .unwrap_or_default();

        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for part in [
            norm_title.as_bytes(),
            b"\0",
            norm_artist.as_bytes(),
            b"\0",
            dur_str.as_bytes(),
        ] {
            for &b in part {
                hash ^= u64::from(b);
                hash = hash.wrapping_mul(0x0100_0000_01b3);
            }
        }
        format!("{hash:016x}")
    }
}

/// Errors raised while fetching, parsing, or caching lyrics.
#[derive(Debug, Error)]
pub enum LyricsError {
    #[error("HTTP request error: {0}")]
    Http(String),
    #[error("JSON parse/serialize error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("lyrics parse error: {0}")]
    Parse(String),
    #[error("lyrics disk cache I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("rate limited by lyrics provider (HTTP 429)")]
    RateLimited,
}

/// Abstract synchronized lyrics source so providers can run sequentially with fallback.
pub trait LyricsProvider: Send + Sync {
    /// Human-readable provider identifier used in logs and cache metadata.
    fn name(&self) -> &'static str;

    /// Returns `true` for optional unofficial third-party providers (disabled by default).
    fn is_unofficial(&self) -> bool {
        false
    }

    /// Returns `true` when the provider can return word-level synced lyrics.
    fn supports_word_sync(&self) -> bool {
        false
    }

    /// Fetches lyrics matching `query`, or `Ok(None)` when no suitable match exists.
    fn fetch(&self, query: &TrackQuery) -> Result<Option<LyricsDocument>, LyricsError>;
}
