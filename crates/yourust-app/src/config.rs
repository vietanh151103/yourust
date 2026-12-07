//! Application TOML configuration for YouRust.

use crate::logging::LogLevel;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;
use yourust_lyrics::{LyricEffectPreset, LyricLayers};

/// UI theme preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

/// General application settings.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    pub log_level: LogLevel,
    pub theme: ThemeMode,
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
    pub discord_rpc: bool,
}

impl Default for PlatformConfig {
    fn default() -> Self {
        Self {
            close_to_tray: true,
            discord_rpc: false,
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
}
