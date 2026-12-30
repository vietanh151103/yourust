//! Lyrics providers, LRC/TTML/QRC/KRC/YRC parsers, fuzzy matching, disk cache, and fallback service.

pub mod betterlyrics;
pub mod binilyrics;
pub mod cache;
pub mod http;
pub mod krc;
pub mod lrc;
pub mod lrclib;
pub mod matching;
pub mod model;
pub mod providers;
pub mod qrc;
pub mod service;
pub mod ttml;
pub mod unison;
pub mod util;
pub mod yrc;

pub use betterlyrics::BetterLyricsProvider;
pub use binilyrics::BiniLyricsProvider;
pub use cache::LyricsCache;
#[cfg(not(windows))]
pub use http::UreqLyricsClient;
#[cfg(windows)]
pub use http::WinHttpLyricsClient;
pub use http::{DefaultLyricsHttpClient, LyricsHttpClient};
pub use krc::{decode_krc_bytes, parse_krc_bytes, parse_krc_text};
pub use lrc::{parse_lrc, parse_plain_lyrics};
pub use lrclib::LrclibProvider;
pub use matching::{
    detect_variant_tags, normalize_artist, normalize_title, score_candidate, MatchCandidate,
    MatchScore, VariantFlags,
};
pub use model::{
    LyricEffectPreset, LyricFormat, LyricLayers, LyricLine, LyricWord, LyricsDocument, LyricsError,
    LyricsProvider, TrackQuery,
};
pub use providers::{
    CustomLrcConfig, CustomLrcProvider, KugouProvider, NeteaseProvider, PlainLyricsProvider,
    QqMusicProvider,
};
pub use qrc::parse_qrc;
pub use service::{populate_transliterations, LyricsService};
pub use ttml::parse_ttml;
pub use unison::UnisonProvider;
pub use util::{merge_roman_lrc, merge_translation_lrc};
pub use yrc::parse_yrc;
