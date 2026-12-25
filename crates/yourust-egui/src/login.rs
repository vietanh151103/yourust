//! WebView2 Google/YouTube Music sign-in bridge backed by `yourust-platform`.

use std::path::PathBuf;

pub enum Outcome {
    Cookie(String),
    Cancelled,
    Failed(String),
}

pub fn spawn(profile_dir: PathBuf, done: impl FnOnce(Outcome) + Send + 'static) {
    std::thread::Builder::new()
        .name("yourust-login".into())
        .spawn(move || {
            let outcome = match yourust_platform::run_webview2_login(&profile_dir) {
                Ok(cookies) => {
                    Outcome::Cookie(yourust_platform::format_netscape_cookie_file(&cookies))
                }
                Err(yourust_platform::AuthError::NotCompleted) => Outcome::Cancelled,
                Err(e) => Outcome::Failed(e.to_string()),
            };
            done(outcome);
        })
        .ok();
}
