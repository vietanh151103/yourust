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

/// Upgrades small Google/YouTube Music `=wN-hN` artwork URLs to at least `target_px`.
pub fn upgrade_cover_art_url(url: &str, target_px: u32) -> String {
    if !(url.contains("lh3.googleusercontent.com") || url.contains("yt3.ggpht.com")) {
        return url.to_string();
    }

    let bytes = url.as_bytes();
    let mut i = 0usize;
    while i + 4 < bytes.len() {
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
                        return format!("{}=w{target_px}-h{target_px}{}", &url[..i], &url[h_end..]);
                    }
                    return url.to_string();
                }
            }
        }
        i += 1;
    }

    url.to_string()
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

/// Decodes cover artwork once, extracts its 3-color palette, resizes, and rounds corners.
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

    let (orig_w, orig_h) = decoded.dimensions();
    if orig_w == 0 || orig_h == 0 {
        return None;
    }

    let aspect = orig_w as f32 / orig_h as f32;
    let cropped = if (0.75..=1.35).contains(&aspect) && orig_w != orig_h {
        let side = orig_w.min(orig_h);
        let x0 = (orig_w - side) / 2;
        let y0 = (orig_h - side) / 2;
        decoded.crop_imm(x0, y0, side, side)
    } else {
        decoded
    };

    let (cw, ch) = cropped.dimensions();
    let fitted = if cw > max_size || ch > max_size {
        cropped.resize(max_size, max_size, FilterType::Triangle)
    } else {
        cropped
    };

    let mut rgba_img = fitted.to_rgba8();
    let (w, h) = rgba_img.dimensions();
    if w == 0 || h == 0 {
        return None;
    }

    let radius = (w.min(h) as f32 * corner_radius_ratio).clamp(4.0, 48.0);
    apply_rounded_corners(rgba_img.as_mut(), w, h, radius);

    Some(PreparedCover {
        width: w,
        height: h,
        rgba: rgba_img.into_raw(),
        palette,
    })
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
            "https://lh3.googleusercontent.com/abc123=w544-h544-l90-rj"
        );

        let already_large = "https://lh3.googleusercontent.com/abc123=w544-h544-l90-rj";
        assert_eq!(upgrade_cover_art_url(already_large, 544), already_large);

        let ytimg = "https://i.ytimg.com/vi/HOxWN893k9k/hqdefault.jpg";
        assert_eq!(upgrade_cover_art_url(ytimg, 544), ytimg);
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
}
