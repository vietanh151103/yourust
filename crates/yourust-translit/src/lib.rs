//! Transliteration skeleton for YouRust (Chinese pinyin and Korean Revised Romanization).
//!
//! Script detection, dictionary-backed pinyin, and Korean phonological rules are scheduled for T10.

/// Detected script category for a lyric line or token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptKind {
    Chinese,
    Korean,
    Latin,
    Other,
}
