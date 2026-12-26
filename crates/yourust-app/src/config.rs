//! Application TOML configuration for YouRust.

use crate::logging::LogLevel;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;
use yourust_lyrics::{CustomLrcConfig, LyricEffectPreset, LyricLayers};

/// Surface rendering style: frosted glass (`Glass`, default) or minimal flat surfaces (`Flat`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SurfaceStyle {
    Flat,
    #[default]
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

const fn default_true() -> bool {
    true
}

/// Visual theme preset inspired by clean native desktop music players.
///
/// [`AppTheme::AppleMusic`] enables lush frosted surfaces and artwork-reactive backdrops by default.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppTheme {
    Flat,
    #[default]
    AppleMusic,
    Fluent,
    Classic,
    Spicy,
    Material3,
    SpinningRecord,
}

impl AppTheme {
    /// All built-in visual theme presets in selector order.
    pub const ALL: [Self; 7] = [
        Self::Flat,
        Self::AppleMusic,
        Self::Fluent,
        Self::Classic,
        Self::Spicy,
        Self::Material3,
        Self::SpinningRecord,
    ];

    /// Encodes the theme preset as a compact `u8` for lock-free UI reads.
    pub const fn to_u8(self) -> u8 {
        match self {
            Self::Flat => 0,
            Self::AppleMusic => 1,
            Self::Fluent => 2,
            Self::Classic => 3,
            Self::Spicy => 4,
            Self::Material3 => 5,
            Self::SpinningRecord => 6,
        }
    }

    /// Decodes a `u8` index back into an [`AppTheme`].
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::AppleMusic,
            2 => Self::Fluent,
            3 => Self::Classic,
            4 => Self::Spicy,
            5 => Self::Material3,
            6 => Self::SpinningRecord,
            _ => Self::Flat,
        }
    }

    /// Short display title for the Settings theme gallery and command palette.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Flat => "Flat",
            Self::AppleMusic => "Apple Music",
            Self::Fluent => "Fluent",
            Self::Classic => "Classic",
            Self::Spicy => "Spicy",
            Self::Material3 => "Material 3",
            Self::SpinningRecord => "Spinning Record",
        }
    }

    /// Concise Vietnamese summary shown below each theme card.
    pub const fn description(self) -> &'static str {
        match self {
            Self::Flat => "Phẳng tối giản, không đổ bóng",
            Self::AppleMusic => "Nền loang màu & kính mờ sống động (Mặc định)",
            Self::Fluent => "Kính mờ nhẹ theo chuẩn Windows 11",
            Self::Classic => "Gọn cổ điển, tương phản cao",
            Self::Spicy => "Nền rực rỡ, lời căn phải nổi bật",
            Self::Material3 => "Bo tròn mềm, tông pastel hiện đại",
            Self::SpinningRecord => "Đĩa than xoay nhịp theo nhạc",
        }
    }

    /// Whether Now Playing renders the subtle multi-stop artwork backdrop shader.
    pub const fn uses_animated_backdrop(self) -> bool {
        matches!(
            self,
            Self::AppleMusic | Self::Fluent | Self::Spicy | Self::SpinningRecord
        )
    }

    /// Whether cards/overlays use tinted translucent surfaces and soft borders.
    pub const fn uses_frosted_surfaces(self) -> bool {
        matches!(
            self,
            Self::AppleMusic | Self::Fluent | Self::Spicy | Self::SpinningRecord
        )
    }

    /// Preview RGB hex swatches `[canvas, surface, accent]` for theme cards.
    pub const fn preview_swatches(self) -> [u32; 3] {
        match self {
            Self::Flat => [0x0F0F11, 0x18181C, 0xFF375F],
            Self::AppleMusic => [0x141118, 0x26202C, 0xFA2D48],
            Self::Fluent => [0x10141A, 0x1E2530, 0x60CDFF],
            Self::Classic => [0x09090B, 0x151518, 0xFF0033],
            Self::Spicy => [0x1A1024, 0x2B1D3B, 0xFF5CA8],
            Self::Material3 => [0x141218, 0x25212C, 0xD0BCFF],
            Self::SpinningRecord => [0x121010, 0x231E1D, 0xFF6B4A],
        }
    }
}

/// General application settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    pub log_level: LogLevel,
    pub theme: ThemeMode,
    pub surface_style: SurfaceStyle,
    pub app_theme: AppTheme,
    pub font: UiFont,
    #[serde(default = "default_true")]
    pub visualizer_enabled: bool,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            log_level: LogLevel::default(),
            theme: ThemeMode::default(),
            surface_style: SurfaceStyle::default(),
            app_theme: AppTheme::default(),
            font: UiFont::default(),
            visualizer_enabled: true,
        }
    }
}

/// Audio playback settings.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackOrder {
    #[default]
    Off,
    Loop,
    Once,
    Shuffle,
}

impl From<PlaybackOrder> for yourust_player::RepeatMode {
    fn from(order: PlaybackOrder) -> Self {
        match order {
            PlaybackOrder::Off => Self::Off,
            PlaybackOrder::Loop => Self::All,
            PlaybackOrder::Once => Self::Once,
            PlaybackOrder::Shuffle => Self::Shuffle,
        }
    }
}

impl From<yourust_player::RepeatMode> for PlaybackOrder {
    fn from(mode: yourust_player::RepeatMode) -> Self {
        use yourust_player::RepeatMode;

        match mode {
            RepeatMode::Off => Self::Off,
            RepeatMode::All | RepeatMode::One => Self::Loop,
            RepeatMode::Once => Self::Once,
            RepeatMode::Shuffle => Self::Shuffle,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlaybackConfig {
    pub volume: u8,
    pub order: PlaybackOrder,
    pub yt_dlp_path: Option<PathBuf>,
    pub js_runtime: String,
}

impl Default for PlaybackConfig {
    fn default() -> Self {
        Self {
            volume: 80,
            order: PlaybackOrder::Off,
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
    pub size_step: i8,
    pub custom: CustomLrcConfig,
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
        let mut original = AppConfig::default();
        original.playback.order = PlaybackOrder::Shuffle;
        let serialized = original.to_toml_string().expect("serialize config");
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
        assert_eq!(def.general.surface_style, SurfaceStyle::Glass);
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
surface_style = "flat"
"#;
        let parsed = AppConfig::from_toml_str(raw).expect("surface_style TOML should parse");
        assert_eq!(parsed.general.surface_style, SurfaceStyle::Flat);
    }

    #[test]
    fn app_theme_defaults_to_flat_and_roundtrips() {
        let def = AppConfig::default();
        assert_eq!(def.general.app_theme, AppTheme::AppleMusic);
        assert!(def.general.visualizer_enabled);
        assert!(!AppTheme::Flat.uses_animated_backdrop());
        assert!(!AppTheme::Flat.uses_frosted_surfaces());
        assert!(AppTheme::AppleMusic.uses_animated_backdrop());
        assert!(AppTheme::AppleMusic.uses_frosted_surfaces());

        for theme in AppTheme::ALL {
            assert_eq!(AppTheme::from_u8(theme.to_u8()), theme);
            assert!(!theme.label().is_empty());
            assert!(!theme.description().is_empty());
        }

        let raw = r#"
[general]
app_theme = "spinning_record"
visualizer_enabled = false
"#;
        let parsed = AppConfig::from_toml_str(raw).expect("app_theme TOML should parse");
        assert_eq!(parsed.general.app_theme, AppTheme::SpinningRecord);
        assert!(!parsed.general.visualizer_enabled);
    }
}
