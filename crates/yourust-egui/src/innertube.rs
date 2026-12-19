//! Minimal InnerTube stream metadata passed between backend and video decoder.

#[derive(Clone, Debug)]
pub struct VideoStream {
    pub url: String,
    pub width: u32,
    pub height: u32,
    pub init_end: u64,
    pub index: (u64, u64),
    pub user_agent: Option<String>,
}
