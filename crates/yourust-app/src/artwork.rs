//! Cover artwork preprocessing and dominant 3-color palette extraction.

use iced::Color;
use image::imageops::FilterType;
use image::GenericImageView;

/// Linearized/sRGB 0..=1 RGB color tuple for backdrop gradients.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RgbColor {
    pub r: f32,
    pub g: f32,
    pub b: f32,
}

impl RgbColor {
    /// Creates an [`RgbColor`] clamping channels to `0.0..=1.0`.
    pub fn new(r: f32, g: f32, b: f32) -> Self {
        Self {
            r: r.clamp(0.0, 1.0),
            g: g.clamp(0.0, 1.0),
            b: b.clamp(0.0, 1.0),
        }
    }

    /// Linearly interpolates between `self` and `other` with `t` clamped to `0.0..=1.0`.
    pub fn lerp(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        if t <= 0.0 {
            return self;
        }
        if t >= 1.0 {
            return other;
        }
        Self {
            r: self.r + (other.r - self.r) * t,
            g: self.g + (other.g - self.g) * t,
            b: self.b + (other.b - self.b) * t,
        }
    }

    /// Converts to an `iced::Color` with the specified opacity.
    pub fn to_iced_color(self, alpha: f32) -> Color {
        Color::from_rgba(self.r, self.g, self.b, alpha.clamp(0.0, 1.0))
    }

    /// Packs RGB with an arbitrary 4th float lane for GPU uniforms.
    pub fn as_vec4(self, w: f32) -> [f32; 4] {
        [self.r, self.g, self.b, w]
    }
}

/// Three dominant backdrop tones extracted from album artwork.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicPalette {
    pub primary: RgbColor,
    pub secondary: RgbColor,
    pub tertiary: RgbColor,
}

impl DynamicPalette {
    /// Deep Apple Music-inspired fallback palette used before artwork loads.
    pub fn default_dark() -> Self {
        Self {
            primary: RgbColor::new(0.24, 0.16, 0.42),
            secondary: RgbColor::new(0.11, 0.24, 0.38),
            tertiary: RgbColor::new(0.07, 0.08, 0.13),
        }
    }

    /// Smoothstep-eased interpolation between `self` and `target`.
    pub fn lerp(&self, target: &Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        let s = t * t * (3.0 - 2.0 * t);
        Self {
            primary: self.primary.lerp(target.primary, s),
            secondary: self.secondary.lerp(target.secondary, s),
            tertiary: self.tertiary.lerp(target.tertiary, s),
        }
    }
}

/// Decoded, resized, and rounded-corner RGBA cover artwork plus its palette.
#[derive(Debug, Clone)]
pub struct PreparedCover {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub palette: DynamicPalette,
}

/// Decoded, center-cropped, Lanczos3-resized, rounded-corner RGBA thumbnail.
#[derive(Debug, Clone)]
pub struct PreparedThumbnail {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Builds an ordered list of high-resolution artwork candidate URLs (sharpest first, original fallback last).
pub fn artwork_candidate_urls(url: &str, target_px: u32) -> Vec<String> {
    if target_px >= 200 {
        if let Some(video_id) = extract_ytimg_video_id(url) {
            let mut out = Vec::with_capacity(5);
            if target_px >= 500 {
                out.push(format!(
                    "https://i.ytimg.com/vi/{video_id}/maxresdefault.jpg"
                ));
            }
            out.push(format!("https://i.ytimg.com/vi/{video_id}/hq720.jpg"));
            out.push(format!("https://i.ytimg.com/vi/{video_id}/sddefault.jpg"));
            out.push(format!("https://i.ytimg.com/vi/{video_id}/hqdefault.jpg"));
            if !out.iter().any(|u| u == url) {
                out.push(url.to_string());
            }
            return out;
        }
    }

    let upgraded = upgrade_google_artwork_url(url, target_px);
    if upgraded != url {
        vec![upgraded, url.to_string()]
    } else {
        vec![url.to_string()]
    }
}

/// Upgrades small Google/YouTube Music `=wN-hN`, `=sN`, or `ytimg` artwork URLs to `target_px`.
pub fn upgrade_cover_art_url(url: &str, target_px: u32) -> String {
    artwork_candidate_urls(url, target_px)
        .into_iter()
        .next()
        .unwrap_or_else(|| url.to_string())
}

fn extract_ytimg_video_id(url: &str) -> Option<&str> {
    let trimmed = url.trim();
    if !(trimmed.contains("i.ytimg.com")
        || trimmed.contains("i9.ytimg.com")
        || trimmed.contains("img.youtube.com"))
    {
        return None;
    }
    let path_only = trimmed.split(['?', '#']).next().unwrap_or(trimmed);
    let marker = if let Some(idx) = path_only.find("/vi/") {
        &path_only[idx + "/vi/".len()..]
    } else {
        let idx = path_only.find("/vi_webp/")?;
        &path_only[idx + "/vi_webp/".len()..]
    };
    let (id, _) = marker.split_once('/')?;
    let valid = (6..=32).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    valid.then_some(id)
}

fn upgrade_google_artwork_url(url: &str, target_px: u32) -> String {
    if !(url.contains("lh3.googleusercontent.com")
        || url.contains("yt3.ggpht.com")
        || url.contains("lh3.google.com"))
    {
        return url.to_string();
    }

    let bytes = url.as_bytes();
    let mut i = 0usize;
    while i + 2 < bytes.len() {
        if bytes[i] == b'=' && bytes[i + 1] == b'w' {
            let w_start = i + 2;
            let mut w_end = w_start;
            while w_end < bytes.len() && bytes[w_end].is_ascii_digit() {
                w_end += 1;
            }
            if w_end > w_start && w_end + 2 < bytes.len() && &bytes[w_end..w_end + 2] == b"-h" {
                let h_start = w_end + 2;
                let mut h_end = h_start;
                while h_end < bytes.len() && bytes[h_end].is_ascii_digit() {
                    h_end += 1;
                }
                if h_end > h_start {
                    let cur_w = url[w_start..w_end].parse::<u32>().unwrap_or(0);
                    let cur_h = url[h_start..h_end].parse::<u32>().unwrap_or(0);
                    if cur_w < target_px || cur_h < target_px {
                        return upgrade_google_quality_flag(format!(
                            "{}=w{target_px}-h{target_px}{}",
                            &url[..i],
                            &url[h_end..]
                        ));
                    }
                    return upgrade_google_quality_flag(url.to_string());
                }
            }
        } else if bytes[i] == b'=' && bytes[i + 1] == b's' {
            let s_start = i + 2;
            let mut s_end = s_start;
            while s_end < bytes.len() && bytes[s_end].is_ascii_digit() {
                s_end += 1;
            }
            if s_end > s_start
                && (s_end == bytes.len() || bytes[s_end] == b'-' || bytes[s_end] == b'?')
            {
                let cur_s = url[s_start..s_end].parse::<u32>().unwrap_or(0);
                if cur_s < target_px {
                    return upgrade_google_quality_flag(format!(
                        "{}=s{target_px}{}",
                        &url[..i],
                        &url[s_end..]
                    ));
                }
                return upgrade_google_quality_flag(url.to_string());
            }
        }
        i += 1;
    }

    upgrade_google_quality_flag(url.to_string())
}

fn upgrade_google_quality_flag(url: String) -> String {
    let bytes = url.as_bytes();
    let mut i = 0usize;
    while i + 2 < bytes.len() {
        if bytes[i] == b'-' && bytes[i + 1] == b'l' && bytes[i + 2].is_ascii_digit() {
            let q_start = i + 2;
            let mut q_end = q_start;
            while q_end < bytes.len() && bytes[q_end].is_ascii_digit() {
                q_end += 1;
            }
            if q_end == bytes.len() || bytes[q_end] == b'-' || bytes[q_end] == b'?' {
                if let Ok(q) = url[q_start..q_end].parse::<u32>() {
                    if q < 95 {
                        return format!("{}-l95{}", &url[..i], &url[q_end..]);
                    }
                }
                return url;
            }
        }
        i += 1;
    }
    url
}

#[derive(Default, Clone, Copy)]
struct ColorBucket {
    weight: f32,
    r_sum: f32,
    g_sum: f32,
    b_sum: f32,
}

impl ColorBucket {
    fn add(&mut self, r: f32, g: f32, b: f32, weight: f32) {
        self.weight += weight;
        self.r_sum += r * weight;
        self.g_sum += g * weight;
        self.b_sum += b * weight;
    }

    fn average(self) -> Option<RgbColor> {
        if self.weight <= 0.0001 {
            return None;
        }
        Some(RgbColor::new(
            self.r_sum / self.weight,
            self.g_sum / self.weight,
            self.b_sum / self.weight,
        ))
    }
}

/// Extracts three contrast-safe dominant colors from an RGBA8 pixel buffer.
pub fn extract_palette_from_rgba(width: u32, height: u32, rgba: &[u8]) -> DynamicPalette {
    let Some(expected_len) = width
        .checked_mul(height)
        .and_then(|pixels| pixels.checked_mul(4))
    else {
        return DynamicPalette::default_dark();
    };
    if width == 0 || height == 0 || rgba.len() < expected_len as usize {
        return DynamicPalette::default_dark();
    }

    let step_x = (width / 32).max(1);
    let step_y = (height / 32).max(1);

    let mut hue_buckets = [ColorBucket::default(); 12];
    let mut neutral_bucket = ColorBucket::default();

    let mut y = 0u32;
    while y < height {
        let mut x = 0u32;
        while x < width {
            let idx = ((y * width + x) * 4) as usize;
            let a = rgba[idx + 3];
            if a >= 128 {
                let r = f32::from(rgba[idx]) / 255.0;
                let g = f32::from(rgba[idx + 1]) / 255.0;
                let b = f32::from(rgba[idx + 2]) / 255.0;
                let (h, s, v) = rgb_to_hsv(r, g, b);

                let mid_value_weight = if v < 0.08 {
                    0.18
                } else if v > 0.94 && s < 0.15 {
                    0.22
                } else {
                    0.55 + (1.0 - (v - 0.52).abs() * 0.8).max(0.15)
                };

                if s >= 0.12 {
                    let bucket_idx = ((h / 30.0).floor() as usize) % 12;
                    let weight = (0.25 + s * 1.8) * mid_value_weight;
                    hue_buckets[bucket_idx].add(r, g, b, weight);
                } else {
                    neutral_bucket.add(r, g, b, 0.35 * mid_value_weight);
                }
            }
            x += step_x;
        }
        y += step_y;
    }

    let mut ranked: Vec<(usize, ColorBucket)> = hue_buckets
        .into_iter()
        .enumerate()
        .filter(|(_, b)| b.weight > 0.01)
        .collect();
    ranked.sort_by(|a, b| b.1.weight.total_cmp(&a.1.weight));

    let fallback = DynamicPalette::default_dark();
    let Some((primary_idx, primary_bucket)) = ranked.first().copied() else {
        let base = neutral_bucket.average().unwrap_or(fallback.primary);
        let primary = normalize_backdrop_color(base, 0.20, 0.44, 0.35);
        let secondary = shift_hsv(primary, 24.0, 0.10, 0.85, 0.20, 0.40, 0.45);
        let tertiary = normalize_backdrop_color(
            RgbColor::new(primary.r * 0.55, primary.g * 0.55, primary.b * 0.62),
            0.09,
            0.24,
            0.35,
        );
        return DynamicPalette {
            primary,
            secondary,
            tertiary,
        };
    };

    let raw_primary = primary_bucket.average().unwrap_or(fallback.primary);
    let primary = normalize_backdrop_color(raw_primary, 0.20, 0.56, 0.78);

    let secondary_candidate = ranked
        .iter()
        .copied()
        .find(|(idx, _)| circular_bucket_distance(*idx, primary_idx) >= 2);

    let (secondary_idx_opt, raw_secondary) = match secondary_candidate {
        Some((idx, b)) => (Some(idx), b.average().unwrap_or(primary)),
        None => (None, shift_hsv(primary, 38.0, 0.06, 0.88, 0.20, 0.52, 0.72)),
    };
    let secondary = normalize_backdrop_color(raw_secondary, 0.20, 0.56, 0.78);

    let tertiary_candidate = ranked.iter().copied().find(|(idx, _)| {
        circular_bucket_distance(*idx, primary_idx) >= 2
            && secondary_idx_opt.is_none_or(|s_idx| circular_bucket_distance(*idx, s_idx) >= 2)
    });

    let raw_tertiary = match tertiary_candidate {
        Some((_, b)) => b.average().unwrap_or(primary),
        None => shift_hsv(primary, -34.0, -0.05, 0.55, 0.09, 0.28, 0.65),
    };
    let tertiary = normalize_backdrop_color(raw_tertiary, 0.09, 0.28, 0.65);

    DynamicPalette {
        primary,
        secondary,
        tertiary,
    }
}

/// Decodes cover artwork once, extracts its 3-color palette, trims letterbox bars, crops 1:1, resizes, and rounds corners.
pub fn prepare_large_cover(
    raw_bytes: &[u8],
    max_size: u32,
    corner_radius_ratio: f32,
) -> Option<PreparedCover> {
    if max_size == 0 || raw_bytes.is_empty() {
        return None;
    }

    let decoded = image::load_from_memory(raw_bytes).ok()?;
    let tiny = decoded.resize_exact(32, 32, FilterType::Nearest).to_rgba8();
    let palette = extract_palette_from_rgba(32, 32, tiny.as_raw());
    drop(tiny);

    let mut rgba_img = trim_crop_and_resize(decoded, max_size)?;
    let (w, h) = rgba_img.dimensions();
    let radius = (w.min(h) as f32 * corner_radius_ratio).clamp(4.0, 64.0);
    apply_rounded_corners(rgba_img.as_mut(), w, h, radius);

    Some(PreparedCover {
        width: w,
        height: h,
        rgba: rgba_img.into_raw(),
        palette,
    })
}

/// Decodes a list/card thumbnail once, trims letterbox bars, crops it square, resizes with `Lanczos3`, and rounds corners.
pub fn prepare_thumbnail(
    raw_bytes: &[u8],
    target_px: u32,
    corner_radius_ratio: f32,
) -> Option<PreparedThumbnail> {
    if target_px == 0 || raw_bytes.is_empty() {
        return None;
    }

    let decoded = image::load_from_memory(raw_bytes).ok()?;
    let mut rgba_img = trim_crop_and_resize(decoded, target_px)?;
    let (w, h) = rgba_img.dimensions();
    let radius = (w.min(h) as f32 * corner_radius_ratio).clamp(4.0, 36.0);
    apply_rounded_corners(rgba_img.as_mut(), w, h, radius);

    Some(PreparedThumbnail {
        width: w,
        height: h,
        rgba: rgba_img.into_raw(),
    })
}

fn trim_crop_and_resize(decoded: image::DynamicImage, target_px: u32) -> Option<image::RgbaImage> {
    let trimmed = trim_black_letterbox(decoded);
    let (orig_w, orig_h) = trimmed.dimensions();
    if orig_w == 0 || orig_h == 0 {
        return None;
    }

    let cropped = if orig_w != orig_h {
        let side = orig_w.min(orig_h);
        let x0 = (orig_w - side) / 2;
        let y0 = (orig_h - side) / 2;
        trimmed.crop_imm(x0, y0, side, side)
    } else {
        trimmed
    };

    let (cw, ch) = cropped.dimensions();
    let downscaled = cw > target_px || ch > target_px;
    let fitted = if downscaled {
        cropped.resize(target_px, target_px, FilterType::Lanczos3)
    } else {
        cropped
    };

    let mut rgba_img = fitted.to_rgba8();
    let (w, h) = rgba_img.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    if downscaled {
        apply_subtle_unsharp(&mut rgba_img, 0.28);
    }
    Some(rgba_img)
}

fn apply_subtle_unsharp(img: &mut image::RgbaImage, amount: f32) {
    let (w, h) = img.dimensions();
    if w < 3 || h < 3 || amount <= 0.0 {
        return;
    }
    let src = img.as_raw().clone();
    let dst = img.as_mut();
    let w_us = w as usize;
    let h_us = h as usize;

    for y in 0..h_us {
        let y0 = y.saturating_sub(1);
        let y2 = (y + 1).min(h_us - 1);
        for x in 0..w_us {
            let x0 = x.saturating_sub(1);
            let x2 = (x + 1).min(w_us - 1);
            let center_idx = (y * w_us + x) * 4;
            for c in 0..3 {
                let mut sum = 0.0f32;
                for ny in [y0, y, y2] {
                    for nx in [x0, x, x2] {
                        sum += f32::from(src[(ny * w_us + nx) * 4 + c]);
                    }
                }
                let blur = sum / 9.0;
                let orig = f32::from(src[center_idx + c]);
                let sharpened = orig + amount * (orig - blur);
                dst[center_idx + c] = sharpened.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

fn trim_black_letterbox(img: image::DynamicImage) -> image::DynamicImage {
    let (w, h) = img.dimensions();
    if w <= h || h < 32 || w < 16 {
        return img;
    }

    let band = (h / 8).clamp(4, 60);
    let top_avg = range_mean_luma(&img, w, 0, band, 1);
    let bot_avg = range_mean_luma(&img, w, h - band, h, 1);
    let mid_avg = range_mean_luma(&img, w, h / 4, (h * 3) / 4, 2);
    if top_avg >= 14.0 || bot_avg >= 14.0 || mid_avg <= 26.0 {
        return img;
    }

    let max_trim = (h / 5).max(1);
    let mut top_trim = 0u32;
    while top_trim < max_trim && row_mean_luma(&img, w, top_trim) < 16.0 {
        top_trim += 1;
    }
    let mut bot_trim = 0u32;
    while bot_trim < max_trim && row_mean_luma(&img, w, h - 1 - bot_trim) < 16.0 {
        bot_trim += 1;
    }

    let new_h = h.saturating_sub(top_trim + bot_trim);
    if top_trim > 0 && bot_trim > 0 && new_h >= h / 2 {
        img.crop_imm(0, top_trim, w, new_h)
    } else {
        img
    }
}

fn range_mean_luma(
    img: &image::DynamicImage,
    w: u32,
    y_start: u32,
    y_end: u32,
    y_step: u32,
) -> f32 {
    let mut sum = 0.0f32;
    let mut count = 0u32;
    let mut y = y_start;
    while y < y_end {
        sum += row_mean_luma(img, w, y);
        count += 1;
        y += y_step.max(1);
    }
    if count == 0 {
        0.0
    } else {
        sum / count as f32
    }
}

fn row_mean_luma(img: &image::DynamicImage, w: u32, y: u32) -> f32 {
    let x_step = (w / 32).max(1);
    let mut sum = 0.0f32;
    let mut count = 0u32;
    let mut x = 0u32;
    while x < w {
        let px = img.get_pixel(x, y);
        let luma = 0.299 * f32::from(px[0]) + 0.587 * f32::from(px[1]) + 0.114 * f32::from(px[2]);
        sum += luma;
        count += 1;
        x += x_step;
    }
    if count == 0 {
        0.0
    } else {
        sum / count as f32
    }
}

fn apply_rounded_corners(rgba: &mut [u8], width: u32, height: u32, radius: f32) {
    let w = width as f32;
    let h = height as f32;
    let half_w = w * 0.5;
    let half_h = h * 0.5;
    let r = radius.min(half_w).min(half_h);
    let corner_span = (r.ceil() as u32).saturating_add(1);

    let x_left_end = corner_span.min(width);
    let x_right_start = width.saturating_sub(corner_span);
    let y_top_end = corner_span.min(height);
    let y_bottom_start = height.saturating_sub(corner_span);

    let mut mask_pixel = |x: u32, y: u32| {
        let px = (x as f32 + 0.5 - half_w).abs() - (half_w - r);
        let py = (y as f32 + 0.5 - half_h).abs() - (half_h - r);
        if px <= 0.0 && py <= 0.0 {
            return;
        }
        let dist = px.max(0.0).hypot(py.max(0.0)) + px.max(py).min(0.0) - r;
        let coverage = (0.5 - dist).clamp(0.0, 1.0);
        let alpha_idx = ((y * width + x) * 4 + 3) as usize;
        let orig_a = f32::from(rgba[alpha_idx]);
        rgba[alpha_idx] = (orig_a * coverage).round().clamp(0.0, 255.0) as u8;
    };

    for y in 0..y_top_end {
        for x in 0..x_left_end {
            mask_pixel(x, y);
        }
        for x in x_right_start.max(x_left_end)..width {
            mask_pixel(x, y);
        }
    }

    for y in y_bottom_start.max(y_top_end)..height {
        for x in 0..x_left_end {
            mask_pixel(x, y);
        }
        for x in x_right_start.max(x_left_end)..width {
            mask_pixel(x, y);
        }
    }
}

fn circular_bucket_distance(a: usize, b: usize) -> usize {
    let diff = a.abs_diff(b);
    diff.min(12 - diff)
}

fn normalize_backdrop_color(color: RgbColor, min_v: f32, max_v: f32, max_s: f32) -> RgbColor {
    let (h, s, v) = rgb_to_hsv(color.r, color.g, color.b);
    let clamped_s = s.clamp(0.0, max_s);
    let clamped_v = v.clamp(min_v, max_v);
    hsv_to_rgb(h, clamped_s, clamped_v)
}

fn shift_hsv(
    color: RgbColor,
    hue_delta_deg: f32,
    sat_delta: f32,
    val_scale: f32,
    min_v: f32,
    max_v: f32,
    max_s: f32,
) -> RgbColor {
    let (h, s, v) = rgb_to_hsv(color.r, color.g, color.b);
    let new_h = (h + hue_delta_deg).rem_euclid(360.0);
    let new_s = (s + sat_delta).clamp(0.0, max_s);
    let new_v = (v * val_scale).clamp(min_v, max_v);
    hsv_to_rgb(new_h, new_s, new_v)
}

fn rgb_to_hsv(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;

    let h = if delta <= 1e-5 {
        0.0
    } else if (max - r).abs() <= 1e-6 {
        60.0 * (((g - b) / delta).rem_euclid(6.0))
    } else if (max - g).abs() <= 1e-6 {
        60.0 * (((b - r) / delta) + 2.0)
    } else {
        60.0 * (((r - g) / delta) + 4.0)
    };

    let s = if max <= 1e-5 { 0.0 } else { delta / max };
    (h.rem_euclid(360.0), s.clamp(0.0, 1.0), max.clamp(0.0, 1.0))
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> RgbColor {
    let h = h.rem_euclid(360.0);
    let c = v * s;
    let x = c * (1.0 - (((h / 60.0) % 2.0) - 1.0).abs());
    let m = v - c;

    let (r1, g1, b1) = if h < 60.0 {
        (c, x, 0.0)
    } else if h < 120.0 {
        (x, c, 0.0)
    } else if h < 180.0 {
        (0.0, c, x)
    } else if h < 240.0 {
        (0.0, x, c)
    } else if h < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };

    RgbColor::new(r1 + m, g1 + m, b1 + m)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
    use std::io::Cursor;

    #[test]
    fn upgrades_small_googleusercontent_artwork_url() {
        let src = "https://lh3.googleusercontent.com/abc123=w120-h120-l90-rj";
        let upgraded = upgrade_cover_art_url(src, 544);
        assert_eq!(
            upgraded,
            "https://lh3.googleusercontent.com/abc123=w544-h544-l95-rj"
        );

        let already_large = "https://lh3.googleusercontent.com/abc123=w544-h544-l95-rj";
        assert_eq!(upgrade_cover_art_url(already_large, 544), already_large);

        let ytimg = "https://i.ytimg.com/vi/HOxWN893k9k/hqdefault.jpg";
        assert_eq!(
            upgrade_cover_art_url(ytimg, 544),
            "https://i.ytimg.com/vi/HOxWN893k9k/maxresdefault.jpg"
        );
    }

    #[test]
    fn extracts_distinct_contrast_safe_palette_from_tri_band_image() {
        let w = 36u32;
        let h = 36u32;
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                let (r, g, b) = if x < 18 {
                    (230, 45, 55) // warm red (dominant)
                } else if y < 22 {
                    (40, 120, 235) // ocean blue (secondary)
                } else {
                    (45, 200, 110) // emerald green (tertiary)
                };
                rgba[idx] = r;
                rgba[idx + 1] = g;
                rgba[idx + 2] = b;
                rgba[idx + 3] = 255;
            }
        }

        let palette = extract_palette_from_rgba(w, h, &rgba);
        assert!(palette.primary.r > palette.primary.b);
        assert!(palette.secondary.b > palette.secondary.r);
        assert!(
            palette
                .primary
                .r
                .max(palette.primary.g)
                .max(palette.primary.b)
                <= 0.60
        );
        assert!(
            palette
                .tertiary
                .r
                .max(palette.tertiary.g)
                .max(palette.tertiary.b)
                <= 0.30
        );

        let empty = extract_palette_from_rgba(0, 0, &[]);
        assert_eq!(empty, DynamicPalette::default_dark());
    }

    #[test]
    fn smooth_palette_lerp_matches_endpoints_and_midpoint() {
        let a = DynamicPalette {
            primary: RgbColor::new(0.0, 0.0, 0.0),
            secondary: RgbColor::new(0.2, 0.4, 0.6),
            tertiary: RgbColor::new(0.1, 0.1, 0.1),
        };
        let b = DynamicPalette {
            primary: RgbColor::new(1.0, 0.8, 0.4),
            secondary: RgbColor::new(0.6, 0.4, 0.2),
            tertiary: RgbColor::new(0.3, 0.3, 0.3),
        };

        assert_eq!(a.lerp(&b, 0.0), a);
        assert_eq!(a.lerp(&b, 1.0), b);

        let mid = a.lerp(&b, 0.5);
        assert!((mid.primary.r - 0.5).abs() < 1e-4);
        assert!((mid.secondary.r - 0.4).abs() < 1e-4);
    }

    #[test]
    fn prepares_rounded_large_cover_from_encoded_png() {
        let mut img = RgbaImage::new(600, 500);
        for pixel in img.pixels_mut() {
            *pixel = Rgba([220, 70, 90, 255]);
        }
        let mut encoded = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(img)
            .write_to(&mut encoded, ImageFormat::Png)
            .expect("encode test PNG");

        let prepared =
            prepare_large_cover(encoded.get_ref(), 440, 0.055).expect("decode and prepare cover");
        assert!(prepared.width <= 440);
        assert!(prepared.height <= 440);
        assert_eq!(prepared.width, prepared.height);
        assert_eq!(prepared.rgba[3], 0);
        let center_idx =
            ((prepared.height / 2 * prepared.width + prepared.width / 2) * 4 + 3) as usize;
        assert_eq!(prepared.rgba[center_idx], 255);
        assert!(prepared.palette.primary.r > prepared.palette.primary.b);
    }

    #[test]
    fn upgrades_google_s_param_and_ytimg_thumbnails() {
        let s_url = "https://lh3.googleusercontent.com/abc=s120-c-k-c0x00ffffff-no-rj";
        assert_eq!(
            upgrade_cover_art_url(s_url, 256),
            "https://lh3.googleusercontent.com/abc=s256-c-k-c0x00ffffff-no-rj"
        );
        let yt_mq = "https://i.ytimg.com/vi/abc123/mqdefault.jpg";
        assert_eq!(
            upgrade_cover_art_url(yt_mq, 256),
            "https://i.ytimg.com/vi/abc123/hq720.jpg"
        );
        let q_url = "https://lh3.googleusercontent.com/xyz=w544-h544-l90-rj";
        assert_eq!(
            upgrade_cover_art_url(q_url, 720),
            "https://lh3.googleusercontent.com/xyz=w720-h720-l95-rj"
        );
    }

    #[test]
    fn strips_ytimg_sqp_and_builds_high_res_candidate_chain() {
        let sqp_url = "https://i.ytimg.com/vi/HOxWN893k9k/sddefault.jpg?sqp=-oaymwE1CKgBEF5IVfKriqkDKAgBFQAAiEIYAXABwAEG8AEB-AH-CYAC0AWKAgwIABABGDkgZShWMA8=&rs=AOn4CLC_example";
        let cands = artwork_candidate_urls(sqp_url, 1080);
        assert_eq!(
            cands,
            vec![
                "https://i.ytimg.com/vi/HOxWN893k9k/maxresdefault.jpg",
                "https://i.ytimg.com/vi/HOxWN893k9k/hq720.jpg",
                "https://i.ytimg.com/vi/HOxWN893k9k/sddefault.jpg",
                "https://i.ytimg.com/vi/HOxWN893k9k/hqdefault.jpg",
                sqp_url,
            ]
        );
        let thumb_cands = artwork_candidate_urls(sqp_url, 384);
        assert_eq!(
            thumb_cands,
            vec![
                "https://i.ytimg.com/vi/HOxWN893k9k/hq720.jpg",
                "https://i.ytimg.com/vi/HOxWN893k9k/sddefault.jpg",
                "https://i.ytimg.com/vi/HOxWN893k9k/hqdefault.jpg",
                sqp_url,
            ]
        );
    }

    #[test]
    fn unsharp_preserves_dimensions_alpha_and_enhances_edge_contrast() {
        let mut img = RgbaImage::new(8, 8);
        for (x, _y, p) in img.enumerate_pixels_mut() {
            let v = if x < 4 { 40 } else { 200 };
            *p = Rgba([v, v, v, 180]);
        }
        apply_subtle_unsharp(&mut img, 0.3);
        assert_eq!(img.dimensions(), (8, 8));
        assert!(img.get_pixel(3, 4)[0] < 40);
        assert!(img.get_pixel(4, 4)[0] > 200);
        assert_eq!(img.get_pixel(3, 4)[3], 180);
        assert_eq!(img.get_pixel(4, 4)[3], 180);
    }

    #[test]
    fn trims_horizontal_black_letterbox_bars_before_square_crop() {
        let mut img = RgbaImage::new(480, 360);
        for (x, y, pixel) in img.enumerate_pixels_mut() {
            if !(45..315).contains(&y) {
                *pixel = Rgba([0, 0, 0, 255]);
            } else {
                let _ = x;
                *pixel = Rgba([210, 90, 60, 255]);
            }
        }
        let mut encoded = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(img)
            .write_to(&mut encoded, ImageFormat::Png)
            .expect("encode letterboxed PNG");

        let cover =
            prepare_large_cover(encoded.get_ref(), 400, 0.055).expect("trim and crop cover");
        assert_eq!(cover.width, cover.height);
        let top_mid_idx = ((10 * cover.width + cover.width / 2) * 4) as usize;
        assert!(
            cover.rgba[top_mid_idx] > 180,
            "top bar should be trimmed so artwork color fills top edge (got r={})",
            cover.rgba[top_mid_idx]
        );
    }

    #[test]
    fn prepares_square_lanczos_thumbnail_from_rectangular_png() {
        let mut img = RgbaImage::new(480, 270);
        for pixel in img.pixels_mut() {
            *pixel = Rgba([60, 140, 240, 255]);
        }
        let mut encoded = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(img)
            .write_to(&mut encoded, ImageFormat::Png)
            .expect("encode test PNG");

        let prepared =
            prepare_thumbnail(encoded.get_ref(), 256, 0.08).expect("prepare square thumb");
        assert_eq!(prepared.width, prepared.height);
        assert!(prepared.width <= 256);
        assert_eq!(prepared.rgba[3], 0);
        let center_idx =
            ((prepared.height / 2 * prepared.width + prepared.width / 2) * 4 + 3) as usize;
        assert_eq!(prepared.rgba[center_idx], 255);
    }
}
