//! Platform integration for YouRust (paths, WebView2 login, Credential Manager/DPAPI,
//! SMTC media keys, tray, global hotkeys, single instance, and Discord Rich Presence).

pub mod cookies;
pub mod credentials;
pub mod discord;
#[cfg(windows)]
pub mod single_instance;
#[cfg(windows)]
pub mod system;
#[cfg(not(windows))]
#[path = "system_stub.rs"]
pub mod system;
#[cfg(windows)]
pub mod webview_login;

use std::env;
use std::path::{Path, PathBuf};
use thiserror::Error;

pub use cookies::{
    apply_set_cookies_to_netscape, cleanup_stale_temp_cookie_files, format_netscape_cookie_file,
    has_youtube_login_cookies, is_relevant_domain, parse_manual_cookies, NetscapeCookie,
    TempCookieFile,
};
pub use credentials::{
    protect_bytes, unprotect_bytes, write_private_file, SessionStatus, SessionStore,
    StorageBackend, CREDENTIAL_TARGET, SPOTIFY_CREDENTIAL_TARGET,
};
pub use discord::{DiscordActivity, DiscordRpcClient};
#[cfg(windows)]
pub use single_instance::{acquire_single_instance, InstanceStatus, SingleInstanceGuard};
pub use system::{
    MediaMetadata, MediaStatus, SystemEvent, SystemIntegration, SystemIntegrationConfig,
    SystemIntegrationStatus,
};
#[cfg(windows)]
pub use webview_login::{
    run_spotify_webview2_login, run_spotify_webview2_login_with_titles, run_webview2_login,
    run_webview2_login_with_titles, run_webview2_silent_refresh, LoginWindowTitles,
};

/// Display name of the application.
pub const APP_NAME: &str = "YouRust";
/// Filesystem and crate slug for the application.
pub const APP_SLUG: &str = "yourust";

/// Errors raised while resolving platform directories.
#[derive(Debug, Error)]
pub enum PlatformError {
    #[error("required environment variable `{0}` is not set")]
    MissingEnvVar(&'static str),
}

/// Errors raised during sign-in, cookie parsing, or secure credential persistence.
#[derive(Debug, Error)]
pub enum AuthError {
    #[error("invalid cookies: {0}")]
    InvalidCookies(String),
    #[error("sign-in was closed before authentication completed")]
    NotCompleted,
    #[error("WebView2 login error: {0}")]
    WebView(String),
    #[error("credential storage error: {0}")]
    Storage(String),
    #[error("file I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Standard directories used by YouRust for configuration, app data, and cache.
///
/// Only resolves `PathBuf` values; callers create directories lazily when needed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
}

impl AppPaths {
    /// Resolves standard platform directories from environment variables.
    pub fn from_env() -> Result<Self, PlatformError> {
        #[cfg(windows)]
        {
            let roaming = env::var_os("APPDATA").ok_or(PlatformError::MissingEnvVar("APPDATA"))?;
            let local =
                env::var_os("LOCALAPPDATA").ok_or(PlatformError::MissingEnvVar("LOCALAPPDATA"))?;
            Ok(Self::from_roots(roaming, local))
        }
        #[cfg(target_os = "macos")]
        {
            let home = env::var_os("HOME").ok_or(PlatformError::MissingEnvVar("HOME"))?;
            Ok(Self::from_macos_home(home))
        }
        #[cfg(all(not(windows), not(target_os = "macos")))]
        {
            let home = env::var_os("HOME").ok_or(PlatformError::MissingEnvVar("HOME"))?;
            Ok(Self::from_xdg(
                home,
                env::var_os("XDG_CONFIG_HOME").map(PathBuf::from),
                env::var_os("XDG_DATA_HOME").map(PathBuf::from),
                env::var_os("XDG_CACHE_HOME").map(PathBuf::from),
            ))
        }
    }

    /// Builds `AppPaths` from explicit roaming and local root directories (Windows layout).
    pub fn from_roots(roaming: impl Into<PathBuf>, local: impl Into<PathBuf>) -> Self {
        let config_dir = roaming.into().join(APP_SLUG);
        let data_dir = local.into().join(APP_SLUG);
        let cache_dir = data_dir.join("cache");
        Self {
            config_dir,
            data_dir,
            cache_dir,
        }
    }

    /// Builds `AppPaths` following macOS conventions (`~/Library/Application Support`, `~/Library/Caches`).
    pub fn from_macos_home(home: impl Into<PathBuf>) -> Self {
        let home = home.into();
        let support = home
            .join("Library")
            .join("Application Support")
            .join(APP_SLUG);
        let cache_dir = home.join("Library").join("Caches").join(APP_SLUG);
        Self {
            config_dir: support.clone(),
            data_dir: support,
            cache_dir,
        }
    }

    /// Builds `AppPaths` following XDG Base Directory rules (ignoring empty or relative overrides).
    pub fn from_xdg(
        home: impl Into<PathBuf>,
        xdg_config: Option<PathBuf>,
        xdg_data: Option<PathBuf>,
        xdg_cache: Option<PathBuf>,
    ) -> Self {
        let home = home.into();
        let pick = |opt: Option<PathBuf>, fallback: &str| -> PathBuf {
            opt.filter(|p| !p.as_os_str().is_empty() && p.is_absolute())
                .unwrap_or_else(|| home.join(fallback))
                .join(APP_SLUG)
        };
        Self {
            config_dir: pick(xdg_config, ".config"),
            data_dir: pick(xdg_data, ".local/share"),
            cache_dir: pick(xdg_cache, ".cache"),
        }
    }

    /// Returns the default `config.toml` file path.
    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join("config.toml")
    }

    /// Returns the configuration directory as a path slice.
    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_paths_from_explicit_roots() {
        let paths = AppPaths::from_roots(
            r"C:\Users\Test\AppData\Roaming",
            r"C:\Users\Test\AppData\Local",
        );
        assert_eq!(
            paths.config_dir,
            PathBuf::from(r"C:\Users\Test\AppData\Roaming\yourust")
        );
        assert_eq!(
            paths.data_dir,
            PathBuf::from(r"C:\Users\Test\AppData\Local\yourust")
        );
        assert_eq!(
            paths.cache_dir,
            PathBuf::from(r"C:\Users\Test\AppData\Local\yourust\cache")
        );
        assert_eq!(
            paths.config_file(),
            PathBuf::from(r"C:\Users\Test\AppData\Roaming\yourust\config.toml")
        );
    }

    #[test]
    fn resolves_macos_paths_from_home() {
        let paths = AppPaths::from_macos_home("/Users/test");
        assert_eq!(
            paths.config_dir,
            PathBuf::from("/Users/test")
                .join("Library")
                .join("Application Support")
                .join("yourust")
        );
        assert_eq!(paths.data_dir, paths.config_dir);
        assert_eq!(
            paths.cache_dir,
            PathBuf::from("/Users/test")
                .join("Library")
                .join("Caches")
                .join("yourust")
        );
    }

    #[test]
    fn resolves_xdg_paths_with_fallbacks_and_ignores_relative_overrides() {
        let defaults = AppPaths::from_xdg(
            "/home/test",
            Some(PathBuf::from("relative/config")),
            None,
            Some(PathBuf::new()),
        );
        assert_eq!(
            defaults.config_dir,
            PathBuf::from("/home/test").join(".config").join("yourust")
        );
        assert_eq!(
            defaults.data_dir,
            PathBuf::from("/home/test")
                .join(".local/share")
                .join("yourust")
        );
        assert_eq!(
            defaults.cache_dir,
            PathBuf::from("/home/test").join(".cache").join("yourust")
        );

        let abs_cfg = std::env::temp_dir().join("yrst-xdg-cfg");
        let abs_data = std::env::temp_dir().join("yrst-xdg-data");
        let abs_cache = std::env::temp_dir().join("yrst-xdg-cache");
        let custom = AppPaths::from_xdg(
            "/home/test",
            Some(abs_cfg.clone()),
            Some(abs_data.clone()),
            Some(abs_cache.clone()),
        );
        assert_eq!(custom.config_dir, abs_cfg.join("yourust"));
        assert_eq!(custom.data_dir, abs_data.join("yourust"));
        assert_eq!(custom.cache_dir, abs_cache.join("yourust"));
    }
}
