//! Video playback via `libmpv2` software renderer (`yourust_player::VideoFrameDecoder`)
//! synced to the main audio engine clock, plus frame analysis for ambient glow and letterbox crop.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use egui::{ColorImage, Pos2, Rect};
use yourust_player::{VideoFrameDecoder, VideoSyncState};

use crate::audio::AudioStatus;
use crate::innertube::VideoStream;

pub struct Frame {
    pub image: ColorImage,
    pub serial: u64,
}

pub const GLOW_SIZE: [usize; 2] = [32, 18];

/// Downsamples `frame` to a 32x18 RGB grid in `0.0..=255.0` for ambient glow smoothing.
pub fn glow_colors(frame: &ColorImage) -> Vec<[f32; 3]> {
    let [sw, sh] = frame.size;
    let [gw, gh] = GLOW_SIZE;
    if sw == 0 || sh == 0 || frame.pixels.is_empty() {
        return vec![[0.0; 3]; gw * gh];
    }
    let mut out = Vec::with_capacity(gw * gh);
    for gy in 0..gh {
        let y0 = (gy * sh) / gh;
        let y1 = (((gy + 1) * sh) / gh).max(y0 + 1).min(sh);
        for gx in 0..gw {
            let x0 = (gx * sw) / gw;
            let x1 = (((gx + 1) * sw) / gw).max(x0 + 1).min(sw);
            let y_step = ((y1 - y0) / 4).max(1);
            let x_step = ((x1 - x0) / 4).max(1);
            let mut sum = [0.0f32; 3];
            let mut count = 0u32;
            for y in (y0..y1).step_by(y_step) {
                let row = y * sw;
                for x in (x0..x1).step_by(x_step) {
                    let px = frame.pixels[row + x];
                    sum[0] += f32::from(px.r());
                    sum[1] += f32::from(px.g());
                    sum[2] += f32::from(px.b());
                    count += 1;
                }
            }
            let n = (count.max(1)) as f32;
            out.push([sum[0] / n, sum[1] / n, sum[2] / n]);
        }
    }
    out
}

/// Detects non-black content UV bounds inside `frame` to crop letterbox / pillarbox bars.
pub fn content_uv(frame: &ColorImage) -> Option<Rect> {
    let [w, h] = frame.size;
    if w < 8 || h < 8 || frame.pixels.len() < w * h {
        return None;
    }
    const BLACK_LUMA_THRESHOLD: u16 = 18;
    let is_lit = |x: usize, y: usize| -> bool {
        let px = frame.pixels[y * w + x];
        let max_c = px.r().max(px.g()).max(px.b());
        u16::from(max_c) > BLACK_LUMA_THRESHOLD
    };

    let x_step = (w / 32).max(1);
    let y_step = (h / 32).max(1);

    let top = (0..h).find(|&y| (0..w).step_by(x_step).any(|x| is_lit(x, y)))?;
    let bottom = (top..h)
        .rev()
        .find(|&y| (0..w).step_by(x_step).any(|x| is_lit(x, y)))?;
    let left = (0..w).find(|&x| (top..=bottom).step_by(y_step).any(|y| is_lit(x, y)))?;
    let right = (left..w)
        .rev()
        .find(|&x| (top..=bottom).step_by(y_step).any(|y| is_lit(x, y)))?;

    if right <= left + 4 || bottom <= top + 4 {
        return None;
    }

    let u0 = (left as f32 / w as f32).clamp(0.0, 0.45);
    let v0 = (top as f32 / h as f32).clamp(0.0, 0.45);
    let u1 = (((right + 1) as f32) / w as f32).clamp(0.55, 1.0);
    let v1 = (((bottom + 1) as f32) / h as f32).clamp(0.55, 1.0);
    Some(Rect::from_min_max(Pos2::new(u0, v0), Pos2::new(u1, v1)))
}

pub struct Player {
    decoder: VideoFrameDecoder,
    sync: Arc<VideoSyncState>,
    status: Arc<AudioStatus>,
    fallback_height: u32,
}

impl Player {
    pub fn start<H>(stream: VideoStream, _http: H, status: Arc<AudioStatus>) -> Self {
        let sync = Arc::new(VideoSyncState::new());
        sync.update(
            status.playing.load(Ordering::Relaxed),
            status.position_smooth().as_millis() as u64,
            status.speed(),
        );
        let fallback_height = stream.height;
        let decoder = VideoFrameDecoder::spawn(
            stream.url,
            stream.user_agent,
            stream.yt_dlp_path,
            stream.cookie_file,
            stream.height,
            stream.ready_at,
            stream.fallback_url,
            Arc::clone(&sync),
        );
        Self {
            decoder,
            sync,
            status,
            fallback_height,
        }
    }

    pub fn height(&self) -> u32 {
        let h = self.decoder.height();
        if h > 0 { h } else { self.fallback_height }
    }

    pub fn take_due(&self) -> Option<Frame> {
        self.sync.update(
            self.status.playing.load(Ordering::Relaxed),
            self.status.position_smooth().as_millis() as u64,
            self.status.speed(),
        );
        let f = self.decoder.take_latest()?;
        let expected = (f.width as usize) * (f.height as usize) * 4;
        if f.rgba.len() != expected {
            return None;
        }
        Some(Frame {
            image: ColorImage::from_rgba_unmultiplied(
                [f.width as usize, f.height as usize],
                &f.rgba,
            ),
            serial: f.serial,
        })
    }

    pub fn failed(&self) -> bool {
        self.decoder.failed()
    }
}

pub struct Loop;

impl Loop {
    pub fn start<H>(_url: String, _http: H, _side: u32) -> Self {
        Self
    }

    pub fn take_due(&mut self, _now: f64, _playing: bool) -> Option<Frame> {
        None
    }

    pub fn failed(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Color32;

    #[test]
    fn glow_colors_samples_grid_in_0_to_255_range() {
        let pixels = vec![Color32::from_rgb(120, 60, 30); 64 * 36];
        let img = ColorImage {
            size: [64, 36],
            source_size: egui::vec2(64.0, 36.0),
            pixels,
        };
        let colors = glow_colors(&img);
        assert_eq!(colors.len(), GLOW_SIZE[0] * GLOW_SIZE[1]);
        assert!((colors[0][0] - 120.0).abs() < 0.01);
        assert!((colors[0][1] - 60.0).abs() < 0.01);
        assert!((colors[0][2] - 30.0).abs() < 0.01);
    }

    #[test]
    fn content_uv_crops_letterbox_bars() {
        let w = 100;
        let h = 100;
        let mut pixels = vec![Color32::BLACK; w * h];
        for y in 20..80 {
            for x in 10..90 {
                pixels[y * w + x] = Color32::from_rgb(200, 200, 200);
            }
        }
        let img = ColorImage {
            size: [w, h],
            source_size: egui::vec2(w as f32, h as f32),
            pixels,
        };
        let uv = content_uv(&img).expect("letterboxed image should report content UV");
        assert!((uv.min.x - 0.10).abs() <= 0.05);
        assert!((uv.max.x - 0.90).abs() <= 0.05);
        assert!((uv.min.y - 0.20).abs() <= 0.05);
        assert!((uv.max.y - 0.80).abs() <= 0.05);
    }
}
