//! Last.fm integration stub.

use std::future::Future;
use std::path::Path;

pub struct Scrobble {
    pub artist: String,
    pub track: String,
    pub album: Option<String>,
    pub timestamp: i64,
    pub duration: Option<u32>,
}

pub fn available() -> bool {
    false
}

pub fn take_revoked() -> bool {
    false
}

pub fn init(_data_dir: &Path) {}

pub fn user() -> Option<String> {
    None
}

pub fn sign_out() {}

pub async fn sign_in<H>(_http: H) -> anyhow::Result<String> {
    anyhow::bail!("Last.fm sign-in is not wired yet")
}

pub fn now_playing<H>(_http: H, _s: &Scrobble) -> impl Future<Output = ()> + Send + 'static {
    async {}
}

pub fn scrobble<H>(_http: H, _s: Scrobble) -> impl Future<Output = ()> + Send + 'static {
    async {}
}
