//! Animated cover canvas stub.

use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct Clip {
    pub frames: Vec<egui::ColorImage>,
    pub delays_ms: Vec<u64>,
}

impl Clip {
    pub fn frame_at(&self, _t: f64) -> Option<&egui::ColorImage> {
        self.frames.first()
    }
}

pub async fn load<H>(_http: H, _url: &str, _side: u32) -> anyhow::Result<Arc<Clip>> {
    anyhow::bail!("Canvas clips not implemented")
}
