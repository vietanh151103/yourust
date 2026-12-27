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
    protect_bytes, unprotect_bytes, SessionStatus, SessionStore, StorageBackend, CREDENTIAL_TARGET,
    SPOTIFY_CREDENTIAL_TARGET,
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
    run_spotify_webview2_login, run_webview2_login, run_webview2_silent_refresh,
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
    /// Resolves paths from Windows environment variables (`APPDATA` and `LOCALAPPDATA`).
    pub fn from_env() -> Result<Self, PlatformError> {
        let roaming = env::var_os("APPDATA").ok_or(PlatformError::MissingEnvVar("APPDATA"))?;
        let local =
            env::var_os("LOCALAPPDATA").ok_or(PlatformError::MissingEnvVar("LOCALAPPDATA"))?;
        Ok(Self::from_roots(roaming, local))
    }

    /// Builds `AppPaths` from explicit roaming and local root directories.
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
}
