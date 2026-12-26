//! WebView2 Google/YouTube Music and Spotify sign-in bridge backed by `yourust-platform`.

use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Site {
    Google,
    Spotify,
}

pub enum Outcome {
    /// For `Google`: Netscape cookie file text. For `Spotify`: raw `sp_dc` cookie value.
    Cookie(String),
    Cancelled,
    Failed(String),
}

pub fn spawn(site: Site, profile_dir: PathBuf, done: impl FnOnce(Outcome) + Send + 'static) {
    let _ = std::thread::Builder::new()
        .name("yourust-login".into())
        .spawn(move || {
            let outcome = match site {
                Site::Google => match yourust_platform::run_webview2_login(&profile_dir) {
                    Ok(cookies) => {
                        Outcome::Cookie(yourust_platform::format_netscape_cookie_file(&cookies))
                    }
                    Err(yourust_platform::AuthError::NotCompleted) => Outcome::Cancelled,
                    Err(e) => Outcome::Failed(e.to_string()),
                },
                Site::Spotify => match yourust_platform::run_spotify_webview2_login(&profile_dir) {
                    Ok(sp_dc) => Outcome::Cookie(sp_dc),
                    Err(yourust_platform::AuthError::NotCompleted) => Outcome::Cancelled,
                    Err(e) => Outcome::Failed(e.to_string()),
                },
            };
            done(outcome);
        });
}

/// Removes an isolated WebView2 profile folder with bounded retries.
pub fn forget(profile_dir: &Path) {
    for attempt in 1..=10 {
        match std::fs::remove_dir_all(profile_dir) {
            Ok(()) => return,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(e) if attempt == 10 => {
                log::warn!(
                    "could not delete WebView2 sign-in profile {}: {e}",
                    profile_dir.display()
                );
            }
            Err(_) => std::thread::sleep(Duration::from_millis(250)),
        }
    }
}
