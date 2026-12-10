//! Application TOML configuration for YouRust.

use crate::logging::LogLevel;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;
use yourust_lyrics::{LyricEffectPreset, LyricLayers};

/// Surface rendering style: flat brightness-stepped surfaces (default) or opt-in frosted glass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SurfaceStyle {
    #[default]
    Flat,
    Glass,
}

impl SurfaceStyle {
    /// Encodes the surface style as a `u8` for lock-free theme lookups.
    pub const fn to_u8(self) -> u8 {
        match self {
            Self::Flat => 0,
            Self::Glass => 1,
        }
    }

    /// Decodes a `u8` value into a [`SurfaceStyle`].
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Glass,
            _ => Self::Flat,
        }
    }

    /// Human-readable Vietnamese label for the Settings UI.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Flat => "Phẳng nhẹ",
            Self::Glass => "Kính mờ",
        }
    }
}

/// UI theme preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

/// Global UI & lyrics font family selectable at runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UiFont {
    #[default]
    SegoeUiVariable,
    Bahnschrift,
    SegoeUi,
    Calibri,
    Georgia,
    Consolas,
}

impl UiFont {
    /// All selectable fonts exposed in the settings UI.
    pub const ALL: [Self; 6] = [
        Self::SegoeUiVariable,
        Self::Bahnschrift,
        Self::SegoeUi,
        Self::Calibri,
        Self::Georgia,
        Self::Consolas,
    ];

    /// Windows system font family name passed to `iced`.
    pub const fn family_name(self) -> &'static str {
        match self {
            Self::SegoeUiVariable => "Segoe UI Variable",
            Self::Bahnschrift => "Bahnschrift",
            Self::SegoeUi => "Segoe UI",
            Self::Calibri => "Calibri",
            Self::Georgia => "Georgia",
            Self::Consolas => "Consolas",
        }
    }

    /// Full display label in font pickers.
    pub const fn label(self) -> &'static str {
        self.family_name()
    }

    /// Short compact label for sidebar / pill toggles.
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::SegoeUiVariable => "Hiện đại",
            Self::Bahnschrift => "Hình học",
            Self::SegoeUi => "Cổ điển",
            Self::Calibri => "Mềm mại",
            Self::Georgia => "Serif",
            Self::Consolas => "Mono",
        }
    }

    /// Encodes the font choice as a compact `u8` for lock-free global state.
    pub const fn to_u8(self) -> u8 {
        match self {
            Self::SegoeUiVariable => 0,
            Self::Bahnschrift => 1,
            Self::SegoeUi => 2,
            Self::Calibri => 3,
            Self::Georgia => 4,
            Self::Consolas => 5,
        }
    }

    /// Decodes a `u8` index back into a [`UiFont`].
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Bahnschrift,
            2 => Self::SegoeUi,
            3 => Self::Calibri,
            4 => Self::Georgia,
            5 => Self::Consolas,
            _ => Self::SegoeUiVariable,
        }
    }

    /// Cycles to the next font in [`Self::ALL`].
    pub fn next(self) -> Self {
        let idx = Self::ALL
            .iter()
            .position(|f| *f == self)
            .map(|i| (i + 1) % Self::ALL.len())
            .unwrap_or(0);
        Self::ALL[idx]
    }

    /// Builds an [`iced::Font`] with the requested weight.
    pub fn iced_font(self, weight: iced::font::Weight) -> iced::Font {
        iced::Font {
            family: iced::font::Family::Name(self.family_name()),
            weight,
            ..iced::Font::DEFAULT
        }
    }
}

/// General application settings.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    pub log_level: LogLevel,
    pub theme: ThemeMode,
    pub surface_style: SurfaceStyle,
    pub font: UiFont,
}

/// Audio playback settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlaybackConfig {
    pub volume: u8,
    pub yt_dlp_path: Option<PathBuf>,
    pub js_runtime: String,
}

impl Default for PlaybackConfig {
    fn default() -> Self {
        Self {
            volume: 80,
            yt_dlp_path: None,
            js_runtime: "node".to_string(),
        }
    }
}

/// Lyrics display and provider settings.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LyricsConfig {
    pub effect_preset: LyricEffectPreset,
    pub layers: LyricLayers,
    pub enable_unofficial_providers: bool,
}

/// Desktop integration settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlatformConfig {
    pub close_to_tray: bool,
    pub smtc: bool,
    pub tray: bool,
    pub global_hotkeys: bool,
    pub single_instance: bool,
    pub discord_rpc: bool,
    /// Discord application client id (required only when `discord_rpc = true`).
    pub discord_client_id: String,
}

impl Default for PlatformConfig {
    fn default() -> Self {
        Self {
            close_to_tray: true,
            smtc: true,
            tray: true,
            global_hotkeys: true,
            single_instance: true,
            discord_rpc: false,
            discord_client_id: String::new(),
        }
    }
}

/// Root configuration structure serialized to `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub general: GeneralConfig,
    pub playback: PlaybackConfig,
    pub lyrics: LyricsConfig,
    pub platform: PlatformConfig,
}

/// Errors raised while loading or saving `AppConfig`.
#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("failed to read or write config file `{path}`: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse TOML configuration: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("failed to serialize TOML configuration: {0}")]
    Serialize(#[from] toml::ser::Error),
}

impl AppConfig {
    /// Clamps or normalizes out-of-range configuration values.
    pub fn sanitize(&mut self) {
        self.playback.volume = self.playback.volume.min(100);
        if self.playback.js_runtime.trim().is_empty() {
            self.playback.js_runtime = "node".to_string();
        }
        self.platform.discord_client_id = self
            .platform
            .discord_client_id
            .chars()
            .filter(char::is_ascii_digit)
            .collect();
    }

    /// Parses configuration from a TOML string and applies sanitization.
    pub fn from_toml_str(raw: &str) -> Result<Self, ConfigError> {
        let mut cfg: Self = toml::from_str(raw)?;
        cfg.sanitize();
        Ok(cfg)
    }

    /// Serializes the configuration into pretty TOML text.
    pub fn to_toml_string(&self) -> Result<String, ConfigError> {
        Ok(toml::to_string_pretty(self)?)
    }

    /// Loads configuration from a file on disk.
    pub fn load_from_path(path: &Path) -> Result<Self, ConfigError> {
        let raw = fs::read_to_string(path).map_err(|source| ConfigError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Self::from_toml_str(&raw)
    }

    /// Saves configuration to a file on disk, creating parent directories if missing.
    pub fn save_to_path(&self, path: &Path) -> Result<(), ConfigError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|source| ConfigError::Io {
                    path: parent.to_path_buf(),
                    source,
                })?;
            }
        }
        let body = self.to_toml_string()?;
        fs::write(path, body).map_err(|source| ConfigError::Io {
            path: path.to_path_buf(),
            source,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_toml_yields_defaults() {
        let cfg = AppConfig::from_toml_str("").expect("empty TOML should parse");
        assert_eq!(cfg, AppConfig::default());
    }

    #[test]
    fn roundtrip_serialization_preserves_values() {
        let original = AppConfig::default();
        let serialized = original.to_toml_string().expect("serialize default config");
        let parsed = AppConfig::from_toml_str(&serialized).expect("re-parse serialized config");
        assert_eq!(parsed, original);
    }

    #[test]
    fn sanitize_clamps_volume_and_blank_runtime() {
        let raw = r#"
[playback]
volume = 150
js_runtime = "   "
"#;
        let cfg = AppConfig::from_toml_str(raw).expect("valid TOML");
        assert_eq!(cfg.playback.volume, 100);
        assert_eq!(cfg.playback.js_runtime, "node");
    }

    #[test]
    fn saves_and_loads_config_in_workspace_target_tmp() {
        let tmp_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("test-tmp");
        let cfg_path = tmp_dir.join("test-config.toml");

        let mut original = AppConfig::default();
        original.playback.volume = 65;
        original.platform.discord_rpc = true;

        original.save_to_path(&cfg_path).expect("save test config");
        let loaded = AppConfig::load_from_path(&cfg_path).expect("load test config");
        assert_eq!(loaded, original);

        let _ = fs::remove_file(&cfg_path);
    }

    #[test]
    fn ui_font_roundtrips_and_cycles() {
        assert_eq!(UiFont::default(), UiFont::SegoeUiVariable);
        let mut cur = UiFont::SegoeUiVariable;
        for (idx, expected) in UiFont::ALL.iter().enumerate() {
            assert_eq!(UiFont::from_u8(expected.to_u8()), *expected);
            assert_eq!(cur, *expected, "cycle mismatch at index {idx}");
            assert!(!expected.family_name().is_empty());
            assert!(!expected.short_label().is_empty());
            cur = cur.next();
        }
        assert_eq!(cur, UiFont::SegoeUiVariable);

        let raw = r#"
[general]
font = "bahnschrift"
"#;
        let parsed = AppConfig::from_toml_str(raw).expect("font TOML should parse");
        assert_eq!(parsed.general.font, UiFont::Bahnschrift);
    }

    #[test]
    fn surface_style_defaults_to_flat_and_roundtrips() {
        let def = AppConfig::default();
        assert_eq!(def.general.surface_style, SurfaceStyle::Flat);
        assert_eq!(
            SurfaceStyle::from_u8(SurfaceStyle::Flat.to_u8()),
            SurfaceStyle::Flat
        );
        assert_eq!(
            SurfaceStyle::from_u8(SurfaceStyle::Glass.to_u8()),
            SurfaceStyle::Glass
        );
        assert!(!SurfaceStyle::Flat.label().is_empty());
        assert!(!SurfaceStyle::Glass.label().is_empty());

        let raw = r#"
[general]
surface_style = "glass"
"#;
        let parsed = AppConfig::from_toml_str(raw).expect("surface_style TOML should parse");
        assert_eq!(parsed.general.surface_style, SurfaceStyle::Glass);
    }
}
