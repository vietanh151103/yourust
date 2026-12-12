//! Minimal InnerTube stream metadata passed between backend and video decoder.

use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct VideoStream {
    pub url: String,
    pub width: u32,
    pub height: u32,
    pub init_end: u64,
    pub index: (u64, u64),
    pub user_agent: Option<String>,
    pub yt_dlp_path: Option<PathBuf>,
    pub cookie_file: Option<PathBuf>,
    pub ready_at: Option<std::time::Instant>,
    pub fallback_url: Option<String>,
}
