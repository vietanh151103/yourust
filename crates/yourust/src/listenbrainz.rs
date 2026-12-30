//! ListenBrainz integration stub.

use std::future::Future;
use std::path::Path;

pub struct Listen {
    pub artist: String,
    pub track: String,
    pub album: Option<String>,
    pub duration: Option<u32>,
    pub timestamp: i64,
    pub video_id: String,
}

pub fn init(_data_dir: &Path) {}

pub fn user() -> Option<String> {
    None
}

pub fn server() -> Option<String> {
    None
}

pub fn server_host() -> Option<String> {
    None
}

pub fn sign_out() {}

pub async fn connect<H>(_http: H, _server: &str, _token: &str) -> anyhow::Result<String> {
    anyhow::bail!("ListenBrainz is not wired yet")
}

pub fn now_playing<H>(_http: H, _s: &Listen) -> impl Future<Output = ()> + Send + 'static {
    async {}
}

pub fn listen<H>(_http: H, _l: Listen) -> impl Future<Output = ()> + Send + 'static {
    async {}
}
