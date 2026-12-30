//! Minimal InnerTube stream metadata passed between backend and video decoder.

#[derive(Clone, Debug)]
pub struct VideoStream {
    pub video_id: String,
    pub max_height: u32,
    pub client_name: &'static str,
    pub url: String,
    pub width: u32,
    pub height: u32,
    pub init_end: u64,
    pub index: (u64, u64),
    pub user_agent: Option<String>,
}
