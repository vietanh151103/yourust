//! Lyrics provider, parser, matching, and sync skeleton for YouRust.
//!
//! Parsers, providers, matching, and disk cache are scheduled for T8 and T9.

use serde::{Deserialize, Serialize};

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
