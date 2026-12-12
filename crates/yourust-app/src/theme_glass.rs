//! Native Rust design tokens & frosted glass styles compiled from the Appletify Apple Music theme.
//!
//! Uses `#FF375F` crimson accents, `#FA586A` hover tint, `#1F1F1F` charcoal surfaces, `#141414`
//! floating sidebar, translucent `rgb(38 38 40 / 88%)` dock capsule, and clean light-mode support.

use crate::artwork::DynamicPalette;
use crate::config::{AppTheme, SurfaceStyle};
use iced::gradient;
use iced::widget::{button, container, progress_bar, scrollable, slider, text_input};
use iced::{Background, Border, Color, Radians, Shadow, Size, Theme, Vector};
use serde::Deserialize;
use std::f32::consts::PI;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::LazyLock;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellMetrics {
    pub title_bar_height: f32,
    pub sidebar_width: f32,
    pub sidebar_collapsed_width: f32,
    pub queue_panel_width: f32,
    pub player_bar_height: f32,
    pub progress_line_height: f32,
    pub progress_line_hover_height: f32,
    pub overlay_alpha: OverlayAlpha,
    pub shell: ShellDetails,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverlayAlpha {
    pub sidebar: f32,
    pub queue: f32,
    pub player_bar: f32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellDetails {
    pub avatar_size: f32,
    pub icon_size: f32,
    pub play_size: f32,
    pub play_icon_size: f32,
    pub volume_width: f32,
    pub track_title_size: f32,
    pub title_side_width: f32,
    pub resize_grip: f32,
    pub edge_seek_target: f32,
    pub cover_zoom: f32,
    pub compact_gap: f32,
    pub gap: f32,
    pub padding: f32,
    pub section_gap: f32,
    pub content_inset: f32,
    selected_alpha: f32,
    rail_alpha: f32,
    gradient_degrees: f32,
    dark_start: String,
    dark_end: String,
    light_start: String,
    light_end: String,
    play_symbol: String,
    favorite_fill: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellSize {
    window_min: [f32; 2],
    pub hit_target_min: f32,
    pub sidebar: SidebarSize,
    pub top_bar: TitleSize,
    pub queue_panel: QueueSize,
    pub now_playing: NowPlayingSize,
}

impl ShellSize {
    pub fn window_min(&self) -> Size {
        Size::new(self.window_min[0], self.window_min[1])
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidebarSize {
    pub collapse_below_window_width: f32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TitleSize {
    pub search_width_max: f32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueSize {
    pub auto_close_below_window_width: f32,
    pub row_height: f32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NowPlayingSize {
    pub cover_min: f32,
    pub cover_max: f32,
    pub lyric_max_width: f32,
}

#[derive(Deserialize)]
pub struct ShellTypeScale {
    pub caption: f32,
    pub body: f32,
    pub subtitle: f32,
    pub title: f32,
}

#[derive(Deserialize)]
pub struct ShellTypography {
    pub scale: ShellTypeScale,
    pub lyric: LyricTokens,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricTokens {
    pub active_size: f32,
    pub inactive_size: f32,
    pub romanization_scale: f32,
    pub translation_active_size: f32,
    pub translation_inactive_size: f32,
    pub blur_by_distance_px: [f32; 5],
    pub opacity_by_distance: [f32; 5],
    pub anchor_from_top: f32,
    pub resume_auto_scroll_after_seconds: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellRadius {
    pub thumb: f32,
    pub button: f32,
    pub cover_large: f32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellMotion {
    pub duration_ms: ShellDurations,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellDurations {
    pub micro: u64,
    pub page: u64,
    pub background_crossfade: u64,
    pub standard: u64,
    pub lyric_line: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ElevationTokens {
    pub cover_glow: CoverGlowTokens,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoverGlowTokens {
    pub blur_px: f32,
    pub alpha: f32,
}

#[derive(Deserialize)]
pub struct ShellTokens {
    pub layout: ShellMetrics,
    pub size: ShellSize,
    pub typography: ShellTypography,
    pub radius: ShellRadius,
    pub motion: ShellMotion,
    pub elevation: ElevationTokens,
}

pub const QUEUE_COVER_PX: f32 = 40.0;
pub const QUEUE_DOUBLE_CLICK_MS: u64 = 450;
pub const LYRIC_FONT_STEP_PX: f32 = 2.0;
pub const LYRIC_WORD_GAP_EM: f32 = 0.26;
pub const LYRIC_LINE_SPACING: f32 = 18.0;
pub const LYRIC_RASTER_SCALE: f32 = 1.5;
pub const NOW_PLAYING_COVER_FRACTION: f32 = 0.44;
pub const NOW_PLAYING_TEXT_RESERVE: f32 = 134.0;
pub const QUEUE_ACTIVE_ALPHA: f32 = 0.14;
pub const LYRIC_OFFSET_STEP_MS: i64 = 100;

pub fn queue_row_style(theme: &Theme, active: bool, drop_target: bool) -> container::Style {
    let background = if active {
        Some(Background::Color(Color::from_rgba(
            1.0,
            1.0,
            1.0,
            QUEUE_ACTIVE_ALPHA,
        )))
    } else {
        None
    };
    container::Style {
        background,
        border: Border {
            color: if drop_target {
                theme.palette().primary
            } else {
                Color::TRANSPARENT
            },
            width: f32::from(drop_target),
            radius: SHELL.radius.thumb.into(),
        },
        ..Default::default()
    }
}

pub static SHELL: LazyLock<ShellTokens> = LazyLock::new(|| {
    serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../.agents/skills/yourust-ui-design/references/design-tokens.json"
    )))
    .expect("embedded shell design tokens must be valid")
});

fn shell_hex(value: &str) -> Color {
    hex_rgb(u32::from_str_radix(value.trim_start_matches('#'), 16).expect("embedded RGB token"))
}

pub fn shell_overlay_style(theme: &Theme, alpha: f32) -> container::Style {
    let tint = if is_dark(theme) {
        Color::BLACK
    } else {
        Color::WHITE
    };
    container::Style {
        background: Some(Color { a: alpha, ..tint }.into()),
        text_color: Some(primary_text_color(theme)),
        ..Default::default()
    }
}

pub fn shell_backdrop_style(theme: &Theme, palette: Option<DynamicPalette>) -> container::Style {
    let layout = &SHELL.layout.shell;
    let dark = is_dark(theme);
    let base = shell_hex(if dark {
        &layout.dark_start
    } else {
        &layout.light_start
    });
    let end = shell_hex(if dark {
        &layout.dark_end
    } else {
        &layout.light_end
    });
    let mut stops = [base, end];
    if let Some(palette) = palette {
        for (stop, tint) in stops.iter_mut().zip([palette.tertiary, palette.primary]) {
            let mut mix = 0.48;
            let foreground = muted_text_color(theme);
            while mix > 0.0 {
                let blended = blend_rgb((stop.r, stop.g, stop.b), tint, mix);
                if contrast_ratio(foreground, blended) >= 4.5 {
                    *stop = blended;
                    break;
                }
                mix -= 0.08;
            }
        }
    }
    container::Style {
        background: Some(Background::Gradient(iced::Gradient::Linear(
            gradient::Linear::new(Radians(layout.gradient_degrees.to_radians()))
                .add_stop(0.0, stops[0])
                .add_stop(1.0, stops[1]),
        ))),
        text_color: Some(primary_text_color(theme)),
        ..Default::default()
    }
}

pub fn shell_control_style(theme: &Theme, status: button::Status, selected: bool) -> button::Style {
    let foreground = primary_text_color(theme);
    let highlighted =
        selected || matches!(status, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        background: highlighted.then(|| {
            Color {
                a: SHELL.layout.shell.selected_alpha,
                ..foreground
            }
            .into()
        }),
        text_color: if status == button::Status::Disabled {
            muted_text_color(theme)
        } else {
            foreground
        },
        border: Border {
            radius: SHELL.radius.thumb.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

pub fn shell_avatar_style(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(
            Color {
                a: SHELL.layout.shell.selected_alpha,
                ..primary_text_color(theme)
            }
            .into(),
        ),
        border: Border {
            radius: SHELL.radius.button.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

pub fn shell_play_symbol() -> Color {
    shell_hex(&SHELL.layout.shell.play_symbol)
}

pub fn shell_favorite() -> Color {
    shell_hex(&SHELL.layout.shell.favorite_fill)
}

pub fn shell_play_style(theme: &Theme, status: button::Status) -> button::Style {
    let mut style = shell_control_style(theme, status, false);
    style.background = Some(Color::WHITE.into());
    style.text_color = shell_play_symbol();
    style.border.radius = SHELL.radius.button.into();
    if matches!(status, button::Status::Hovered | button::Status::Pressed) {
        style.border.width = 2.0;
        style.border.color = shell_play_symbol();
    } else if !is_dark(theme) {
        style.border.width = 1.0;
        style.border.color = shell_play_symbol();
    }
    style
}

pub fn shell_search_style(theme: &Theme, status: text_input::Status) -> text_input::Style {
    let mut style = glass_search_input_style(theme, status);
    style.background = Color {
        a: SHELL.layout.overlay_alpha.player_bar,
        ..if is_dark(theme) {
            Color::BLACK
        } else {
            Color::WHITE
        }
    }
    .into();
    style.border.radius = SHELL.radius.button.into();
    style.border.color = if matches!(status, text_input::Status::Focused) {
        primary_text_color(theme)
    } else {
        Color {
            a: SHELL.layout.shell.selected_alpha,
            ..primary_text_color(theme)
        }
    };
    style.selection = Color {
        a: SHELL.layout.shell.rail_alpha,
        ..primary_text_color(theme)
    };
    style
}

pub fn shell_progress_style(theme: &Theme) -> progress_bar::Style {
    let rail_alpha = if is_dark(theme) {
        SHELL.layout.shell.rail_alpha
    } else {
        1.0 - SHELL.layout.shell.rail_alpha
    };
    progress_bar::Style {
        background: Color {
            a: rail_alpha,
            ..if is_dark(theme) {
                Color::WHITE
            } else {
                Color::BLACK
            }
        }
        .into(),
        bar: Color::WHITE.into(),
        border: Border::default(),
    }
}

pub fn shell_invisible_slider(theme: &Theme, status: slider::Status) -> slider::Style {
    let mut style = glass_slider_style(theme, status, false);
    style.rail.backgrounds = (Color::TRANSPARENT.into(), Color::TRANSPARENT.into());
    style.handle.shape = slider::HandleShape::Circle { radius: 0.0 };
    style.handle.border_width = 0.0;
    style
}

pub fn shell_volume_style(theme: &Theme, status: slider::Status) -> slider::Style {
    let mut style = glass_slider_style(theme, status, false);
    let peer = primary_text_color(theme);
    style.rail.backgrounds = (
        peer.into(),
        Color {
            a: SHELL.layout.shell.rail_alpha,
            ..peer
        }
        .into(),
    );
    style.handle.background = peer.into();
    style.handle.border_width = 0.0;
    style
}

static ACTIVE_SURFACE_STYLE: AtomicU8 = AtomicU8::new(1);
static ACTIVE_APP_THEME: AtomicU8 = AtomicU8::new(1);

/// Updates the active surface rendering mode (`Glass` by default, `Flat` opt-out).
pub fn set_active_surface_style(style: SurfaceStyle) {
    ACTIVE_SURFACE_STYLE.store(style.to_u8(), Ordering::Relaxed);
}

/// Returns the active surface rendering mode.
pub fn active_surface_style() -> SurfaceStyle {
    SurfaceStyle::from_u8(ACTIVE_SURFACE_STYLE.load(Ordering::Relaxed))
}

/// Updates the active UI visual theme preset (`AppleMusic` by default).
pub fn set_active_app_theme(theme: AppTheme) {
    ACTIVE_APP_THEME.store(theme.to_u8(), Ordering::Relaxed);
}

/// Returns the active UI visual theme preset.
pub fn active_app_theme() -> AppTheme {
    AppTheme::from_u8(ACTIVE_APP_THEME.load(Ordering::Relaxed))
}

fn is_glass_enabled() -> bool {
    active_app_theme().uses_frosted_surfaces() || active_surface_style() == SurfaceStyle::Glass
}

const fn hex_rgb(hex: u32) -> Color {
    Color::from_rgb(
        ((hex >> 16) & 0xFF) as f32 / 255.0,
        ((hex >> 8) & 0xFF) as f32 / 255.0,
        (hex & 0xFF) as f32 / 255.0,
    )
}

fn srgb_channel_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn relative_luminance(c: Color) -> f32 {
    0.2126 * srgb_channel_to_linear(c.r)
        + 0.7152 * srgb_channel_to_linear(c.g)
        + 0.0722 * srgb_channel_to_linear(c.b)
}

/// Computes the WCAG 2.x contrast ratio (`1.0..=21.0`) between two opaque colors.
pub fn contrast_ratio(a: Color, b: Color) -> f32 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

pub fn token_bg(theme: &Theme) -> Color {
    let dark = is_dark(theme);
    match (active_app_theme(), dark) {
        (AppTheme::Flat, true) => hex_rgb(0x0F0F11),
        (AppTheme::Flat, false) => hex_rgb(0xF5F5F7),
        (AppTheme::AppleMusic, true) => hex_rgb(0x111014),
        (AppTheme::AppleMusic, false) => hex_rgb(0xF6F6F9),
        (AppTheme::Fluent, true) => hex_rgb(0x10141A),
        (AppTheme::Fluent, false) => hex_rgb(0xF3F6FA),
        (AppTheme::Classic, true) => hex_rgb(0x09090B),
        (AppTheme::Classic, false) => hex_rgb(0xFAFAFA),
        (AppTheme::Spicy, true) => hex_rgb(0x160F1D),
        (AppTheme::Spicy, false) => hex_rgb(0xFAF3F8),
        (AppTheme::Material3, true) => hex_rgb(0x141218),
        (AppTheme::Material3, false) => hex_rgb(0xFEF7FF),
        (AppTheme::SpinningRecord, true) => hex_rgb(0x121010),
        (AppTheme::SpinningRecord, false) => hex_rgb(0xFBF6F3),
    }
}

pub fn token_surface(theme: &Theme) -> Color {
    let dark = is_dark(theme);
    match (active_app_theme(), dark) {
        (AppTheme::Flat, true) => hex_rgb(0x18181B),
        (AppTheme::Flat, false) => hex_rgb(0xFFFFFF),
        (AppTheme::AppleMusic, true) => hex_rgb(0x1A1820),
        (AppTheme::AppleMusic, false) => hex_rgb(0xFFFFFF),
        (AppTheme::Fluent, true) => hex_rgb(0x171D26),
        (AppTheme::Fluent, false) => hex_rgb(0xFFFFFF),
        (AppTheme::Classic, true) => hex_rgb(0x131316),
        (AppTheme::Classic, false) => hex_rgb(0xFFFFFF),
        (AppTheme::Spicy, true) => hex_rgb(0x21172D),
        (AppTheme::Spicy, false) => hex_rgb(0xFFFFFF),
        (AppTheme::Material3, true) => hex_rgb(0x1E1B24),
        (AppTheme::Material3, false) => hex_rgb(0xF3EDF7),
        (AppTheme::SpinningRecord, true) => hex_rgb(0x1C1817),
        (AppTheme::SpinningRecord, false) => hex_rgb(0xFFFFFF),
    }
}

fn token_surface_raised(theme: &Theme) -> Color {
    let dark = is_dark(theme);
    match (active_app_theme(), dark) {
        (AppTheme::Flat, true) => hex_rgb(0x222226),
        (AppTheme::Flat, false) => hex_rgb(0xFFFFFF),
        (AppTheme::AppleMusic, true) => hex_rgb(0x24212B),
        (AppTheme::Fluent, true) => hex_rgb(0x202834),
        (AppTheme::Classic, true) => hex_rgb(0x1C1C20),
        (AppTheme::Spicy, true) => hex_rgb(0x2B1F3B),
        (AppTheme::Material3, true) => hex_rgb(0x282430),
        (AppTheme::SpinningRecord, true) => hex_rgb(0x26201E),
        (_, false) => hex_rgb(0xFFFFFF),
    }
}

fn token_surface_hover(theme: &Theme) -> Color {
    let dark = is_dark(theme);
    match (active_app_theme(), dark) {
        (AppTheme::Flat, true) => hex_rgb(0x2B2B30),
        (AppTheme::Flat, false) => hex_rgb(0xECECEF),
        (AppTheme::Fluent, true) => hex_rgb(0x283242),
        (AppTheme::Spicy, true) => hex_rgb(0x362749),
        (AppTheme::Material3, true) => hex_rgb(0x322D3D),
        (AppTheme::Material3, false) => hex_rgb(0xE8E0F0),
        (_, true) => hex_rgb(0x2D2B33),
        (_, false) => hex_rgb(0xECECEF),
    }
}

fn token_border(theme: &Theme) -> Color {
    if is_dark(theme) {
        Color::from_rgba(1.0, 1.0, 1.0, 31.0 / 255.0)
    } else {
        Color::from_rgba(0.0, 0.0, 0.0, 26.0 / 255.0)
    }
}

fn blend_rgb(base: (f32, f32, f32), tint: crate::artwork::RgbColor, mix: f32) -> Color {
    let m = mix.clamp(0.0, 1.0);
    Color::from_rgb(
        base.0 * (1.0 - m) + tint.r * m,
        base.1 * (1.0 - m) + tint.g * m,
        base.2 * (1.0 - m) + tint.b * m,
    )
}

fn is_dark(theme: &Theme) -> bool {
    !matches!(theme, Theme::Light)
}

fn vertical_glass_gradient(top: Color, bottom: Color) -> Background {
    Background::Gradient(iced::Gradient::Linear(
        gradient::Linear::new(Radians(PI))
            .add_stop(0.0, top)
            .add_stop(1.0, bottom),
    ))
}

fn diagonal_accent_gradient(start: Color, end: Color) -> Background {
    Background::Gradient(iced::Gradient::Linear(
        gradient::Linear::new(Radians(PI * 0.72))
            .add_stop(0.0, start)
            .add_stop(1.0, end),
    ))
}

/// Primary accent token for dark mode (`#FF375F`, aligned with `design-tokens.json`).
pub fn accent_color() -> Color {
    hex_rgb(0xFF375F)
}

/// Theme-aware accent token matching the active [`AppTheme`] with WCAG AA contrast.
pub fn accent_color_for(theme: &Theme) -> Color {
    let dark = is_dark(theme);
    match (active_app_theme(), dark) {
        (AppTheme::Flat, true) => hex_rgb(0xFF375F),
        (AppTheme::Flat, false) => hex_rgb(0xD60017),
        (AppTheme::AppleMusic, true) => hex_rgb(0xFA2D48),
        (AppTheme::AppleMusic, false) => hex_rgb(0xC8001A),
        (AppTheme::Fluent, true) => hex_rgb(0x60CDFF),
        (AppTheme::Fluent, false) => hex_rgb(0x005A9E),
        (AppTheme::Classic, true) => hex_rgb(0xFF3D5A),
        (AppTheme::Classic, false) => hex_rgb(0xC6001E),
        (AppTheme::Spicy, true) => hex_rgb(0xFF6EC7),
        (AppTheme::Spicy, false) => hex_rgb(0xAD146E),
        (AppTheme::Material3, true) => hex_rgb(0xD0BCFF),
        (AppTheme::Material3, false) => hex_rgb(0x6750A4),
        (AppTheme::SpinningRecord, true) => hex_rgb(0xFF785A),
        (AppTheme::SpinningRecord, false) => hex_rgb(0xC43E1C),
    }
}

/// High-contrast foreground on `accent_color_for` (`#0F0F11` dark / `#FFFFFF` light, >= 4.5:1).
pub fn on_accent_color(theme: &Theme) -> Color {
    if is_dark(theme) {
        hex_rgb(0x0F0F11)
    } else {
        Color::WHITE
    }
}

/// Semantic danger token (`#FF6B6B` dark / `#C62828` light).
pub fn danger_color(theme: &Theme) -> Color {
    if is_dark(theme) {
        hex_rgb(0xFF6B6B)
    } else {
        hex_rgb(0xC62828)
    }
}

/// High-contrast foreground on `danger_color` (`#0F0F11` dark / `#FFFFFF` light, >= 4.5:1).
pub fn on_danger_color(theme: &Theme) -> Color {
    if is_dark(theme) {
        hex_rgb(0x0F0F11)
    } else {
        Color::WHITE
    }
}

/// Keyboard focus ring color (`#FF375F` dark / `#D60017` light).
pub fn focus_ring_color(theme: &Theme) -> Color {
    accent_color_for(theme)
}

/// Secondary highlight (`#FA586A`).
pub fn accent_hover_color() -> Color {
    Color::from_rgb(0.980, 0.345, 0.416)
}

/// Deep play-button crimson (`#D60017`).
pub fn accent_deep_color() -> Color {
    hex_rgb(0xD60017)
}

/// Primary readable foreground color (`#F4F4F6` dark / `#1B1B1E` light).
pub fn primary_text_color(theme: &Theme) -> Color {
    if is_dark(theme) {
        hex_rgb(0xF4F4F6)
    } else {
        hex_rgb(0x1B1B1E)
    }
}

/// Muted secondary foreground color (`#A8A8B0` dark / `#5B5B63` light).
pub fn muted_text_color(theme: &Theme) -> Color {
    if is_dark(theme) {
        hex_rgb(0xA8A8B0)
    } else {
        hex_rgb(0x5B5B63)
    }
}

/// Workspace backdrop: flat `token_bg` for Flat/Classic/Material3, subtle gradient for frosted themes.
pub fn app_backdrop_style(theme: &Theme) -> container::Style {
    let preset = active_app_theme();
    let bg = if preset == AppTheme::Flat || !is_glass_enabled() {
        Background::Color(token_bg(theme))
    } else if is_dark(theme) {
        let base = token_bg(theme);
        let accent = accent_color_for(theme);
        let mid = Color::from_rgb(
            base.r * 0.92 + accent.r * 0.04,
            base.g * 0.92 + accent.g * 0.04,
            base.b * 0.92 + accent.b * 0.05,
        );
        Background::Gradient(iced::Gradient::Linear(
            gradient::Linear::new(Radians(PI * 0.92))
                .add_stop(0.0, base)
                .add_stop(0.55, mid)
                .add_stop(1.0, token_surface(theme)),
        ))
    } else {
        let base = token_bg(theme);
        vertical_glass_gradient(
            base,
            Color::from_rgb(
                (base.r + 0.025).min(1.0),
                (base.g + 0.025).min(1.0),
                (base.b + 0.028).min(1.0),
            ),
        )
    };
    container::Style {
        background: Some(bg),
        text_color: Some(primary_text_color(theme)),
        ..Default::default()
    }
}

/// Floating Apple Music sidebar (`rgb(20, 20, 20)` dark translucent surface).
pub fn glass_sidebar_style(theme: &Theme) -> container::Style {
    if is_dark(theme) {
        container::Style {
            background: Some(vertical_glass_gradient(
                Color::from_rgba(0.085, 0.085, 0.092, 0.95),
                Color::from_rgba(0.068, 0.068, 0.075, 0.92),
            )),
            border: Border {
                radius: 18.0.into(),
                width: 1.0,
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.09),
            },
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.38),
                offset: Vector::new(0.0, 10.0),
                blur_radius: 24.0,
            },
            text_color: Some(primary_text_color(theme)),
        }
    } else {
        container::Style {
            background: Some(vertical_glass_gradient(
                Color::from_rgba(0.95, 0.955, 0.97, 0.90),
                Color::from_rgba(0.92, 0.93, 0.955, 0.84),
            )),
            border: Border {
                radius: 18.0.into(),
                width: 1.0,
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.08),
            },
            shadow: Shadow {
                color: Color::from_rgba(0.08, 0.10, 0.16, 0.08),
                offset: Vector::new(0.0, 8.0),
                blur_radius: 22.0,
            },
            text_color: Some(primary_text_color(theme)),
        }
    }
}

/// Subtle sub-card inside the sidebar (account status block).
pub fn glass_account_card_style(theme: &Theme) -> container::Style {
    if is_dark(theme) {
        container::Style {
            background: Some(vertical_glass_gradient(
                Color::from_rgba(1.0, 1.0, 1.0, 0.065),
                Color::from_rgba(1.0, 1.0, 1.0, 0.03),
            )),
            border: Border {
                radius: 14.0.into(),
                width: 1.0,
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.10),
            },
            ..Default::default()
        }
    } else {
        container::Style {
            background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.78))),
            border: Border {
                radius: 14.0.into(),
                width: 1.0,
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.08),
            },
            ..Default::default()
        }
    }
}

/// Appletify floating pill bottom player dock (`rgb(38, 38, 40)` glass + specular top/bottom rim).
pub fn glass_dock_style(theme: &Theme) -> container::Style {
    if is_dark(theme) {
        container::Style {
            background: Some(vertical_glass_gradient(
                Color::from_rgba(0.165, 0.165, 0.178, 0.92),
                Color::from_rgba(0.135, 0.135, 0.148, 0.88),
            )),
            border: Border {
                radius: 28.0.into(),
                width: 1.0,
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.14),
            },
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.48),
                offset: Vector::new(0.0, 12.0),
                blur_radius: 34.0,
            },
            text_color: Some(primary_text_color(theme)),
        }
    } else {
        container::Style {
            background: Some(vertical_glass_gradient(
                Color::from_rgba(1.0, 1.0, 1.0, 0.94),
                Color::from_rgba(0.955, 0.96, 0.975, 0.88),
            )),
            border: Border {
                radius: 28.0.into(),
                width: 1.0,
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.09),
            },
            shadow: Shadow {
                color: Color::from_rgba(0.08, 0.10, 0.16, 0.14),
                offset: Vector::new(0.0, 10.0),
                blur_radius: 26.0,
            },
            text_color: Some(primary_text_color(theme)),
        }
    }
}

/// Hero glass banner at the top of Album / Artist / Playlist detail views.
pub fn glass_hero_style(theme: &Theme) -> container::Style {
    if is_dark(theme) {
        container::Style {
            background: Some(vertical_glass_gradient(
                Color::from_rgba(0.22, 0.22, 0.24, 0.72),
                Color::from_rgba(0.13, 0.13, 0.14, 0.56),
            )),
            border: Border {
                radius: 18.0.into(),
                width: 1.0,
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.10),
            },
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.34),
                offset: Vector::new(0.0, 10.0),
                blur_radius: 24.0,
            },
            ..Default::default()
        }
    } else {
        container::Style {
            background: Some(vertical_glass_gradient(
                Color::from_rgba(1.0, 1.0, 1.0, 0.92),
                Color::from_rgba(0.95, 0.96, 0.98, 0.82),
            )),
            border: Border {
                radius: 18.0.into(),
                width: 1.0,
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.08),
            },
            shadow: Shadow {
                color: Color::from_rgba(0.08, 0.10, 0.16, 0.08),
                offset: Vector::new(0.0, 8.0),
                blur_radius: 20.0,
            },
            ..Default::default()
        }
    }
}

/// Card surface for Album, Artist, and Playlist shelves (`Flat` default, `Glass` opt-in).
pub fn glass_card_style(theme: &Theme, status: button::Status) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    if !is_glass_enabled() {
        return button::Style {
            background: Some(Background::Color(if hovered {
                token_surface_hover(theme)
            } else {
                token_surface(theme)
            })),
            text_color: primary_text_color(theme),
            border: Border {
                radius: 12.0.into(),
                width: 1.0,
                color: if hovered {
                    accent_color_for(theme)
                } else {
                    token_border(theme)
                },
            },
            shadow: Shadow::default(),
        };
    }

    if is_dark(theme) {
        button::Style {
            background: Some(Background::Color(if hovered {
                Color::from_rgba(1.0, 1.0, 1.0, 0.095)
            } else {
                Color::from_rgba(1.0, 1.0, 1.0, 0.035)
            })),
            text_color: primary_text_color(theme),
            border: Border {
                radius: 16.0.into(),
                width: 1.0,
                color: if hovered {
                    Color::from_rgba(1.0, 0.216, 0.373, 0.42)
                } else {
                    Color::from_rgba(1.0, 1.0, 1.0, 0.05)
                },
            },
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, if hovered { 0.42 } else { 0.16 }),
                offset: Vector::new(0.0, if hovered { 12.0 } else { 4.0 }),
                blur_radius: if hovered { 26.0 } else { 12.0 },
            },
        }
    } else {
        button::Style {
            background: Some(Background::Color(if hovered {
                Color::from_rgba(1.0, 1.0, 1.0, 0.98)
            } else {
                Color::from_rgba(1.0, 1.0, 1.0, 0.78)
            })),
            text_color: primary_text_color(theme),
            border: Border {
                radius: 16.0.into(),
                width: 1.0,
                color: if hovered {
                    Color::from_rgba(0.839, 0.0, 0.090, 0.46)
                } else {
                    Color::from_rgba(0.0, 0.0, 0.0, 0.06)
                },
            },
            shadow: Shadow {
                color: Color::from_rgba(0.08, 0.10, 0.16, if hovered { 0.18 } else { 0.06 }),
                offset: Vector::new(0.0, if hovered { 10.0 } else { 4.0 }),
                blur_radius: if hovered { 22.0 } else { 12.0 },
            },
        }
    }
}

/// Sidebar navigation pill: brightness-stepped `surfaceHover` in Flat mode, frosted crimson rim in Glass.
pub fn nav_pill_style(theme: &Theme, status: button::Status, active: bool) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    let dark = is_dark(theme);
    let accent = accent_color_for(theme);
    if !is_glass_enabled() {
        return button::Style {
            background: Some(Background::Color(if active {
                token_surface_hover(theme)
            } else if hovered {
                token_surface_raised(theme)
            } else {
                Color::TRANSPARENT
            })),
            text_color: if active {
                if dark {
                    primary_text_color(theme)
                } else {
                    accent
                }
            } else if hovered {
                primary_text_color(theme)
            } else {
                muted_text_color(theme)
            },
            border: Border {
                radius: 10.0.into(),
                width: if active { 1.0 } else { 0.0 },
                color: if active {
                    token_border(theme)
                } else {
                    Color::TRANSPARENT
                },
            },
            shadow: Shadow::default(),
        };
    }

    if active {
        button::Style {
            background: Some(Background::Color(Color::from_rgba(
                accent.r,
                accent.g,
                accent.b,
                if dark { 0.18 } else { 0.13 },
            ))),
            text_color: if dark { Color::WHITE } else { accent },
            border: Border {
                radius: 11.0.into(),
                width: 1.0,
                color: Color::from_rgba(accent.r, accent.g, accent.b, 0.38),
            },
            shadow: Shadow {
                color: Color::from_rgba(
                    accent.r,
                    accent.g,
                    accent.b,
                    if dark { 0.16 } else { 0.10 },
                ),
                offset: Vector::new(0.0, 4.0),
                blur_radius: 12.0,
            },
        }
    } else if hovered {
        let bg = if dark {
            Color::from_rgba(1.0, 1.0, 1.0, 0.065)
        } else {
            Color::from_rgba(accent.r, accent.g, accent.b, 0.08)
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: if dark {
                primary_text_color(theme)
            } else {
                accent
            },
            border: Border {
                radius: 11.0.into(),
                width: 1.0,
                color: Color::from_rgba(1.0, 1.0, 1.0, if dark { 0.08 } else { 0.18 }),
            },
            ..Default::default()
        }
    } else {
        button::Style {
            background: Some(Background::Color(Color::TRANSPARENT)),
            text_color: muted_text_color(theme),
            border: Border {
                radius: 11.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

/// Capsule button used across main pages (`Flat` default uses exact WCAG AA `onAccent` on `accentDefault`).
pub fn glass_action_pill_style(
    theme: &Theme,
    status: button::Status,
    primary: bool,
) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    let accent = accent_color_for(theme);
    if primary {
        if !is_glass_enabled() {
            return button::Style {
                background: Some(Background::Color(if hovered {
                    accent_hover_color()
                } else {
                    accent
                })),
                text_color: on_accent_color(theme),
                border: Border {
                    radius: 999.0.into(),
                    ..Default::default()
                },
                shadow: Shadow::default(),
            };
        }
        return button::Style {
            background: Some(diagonal_accent_gradient(
                accent_deep_color(),
                accent_color(),
            )),
            text_color: Color::WHITE,
            border: Border {
                radius: 999.0.into(),
                width: 1.0,
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.26),
            },
            shadow: Shadow {
                color: Color::from_rgba(accent.r, accent.g, accent.b, 0.30),
                offset: Vector::new(0.0, 5.0),
                blur_radius: 14.0,
            },
        };
    }

    if !is_glass_enabled() {
        return button::Style {
            background: Some(Background::Color(if hovered {
                token_surface_hover(theme)
            } else {
                token_surface_raised(theme)
            })),
            text_color: primary_text_color(theme),
            border: Border {
                radius: 999.0.into(),
                width: 1.0,
                color: token_border(theme),
            },
            shadow: Shadow::default(),
        };
    }

    if is_dark(theme) {
        button::Style {
            background: Some(vertical_glass_gradient(
                Color::from_rgba(0.22, 0.22, 0.235, if hovered { 0.95 } else { 0.82 }),
                Color::from_rgba(0.17, 0.17, 0.185, if hovered { 0.90 } else { 0.74 }),
            )),
            text_color: primary_text_color(theme),
            border: Border {
                radius: 999.0.into(),
                width: 1.0,
                color: Color::from_rgba(1.0, 1.0, 1.0, if hovered { 0.22 } else { 0.11 }),
            },
            ..Default::default()
        }
    } else {
        button::Style {
            background: Some(Background::Color(Color::from_rgba(
                1.0,
                1.0,
                1.0,
                if hovered { 0.98 } else { 0.84 },
            ))),
            text_color: primary_text_color(theme),
            border: Border {
                radius: 999.0.into(),
                width: 1.0,
                color: Color::from_rgba(
                    accent.r,
                    accent.g,
                    accent.b,
                    if hovered { 0.50 } else { 0.22 },
                ),
            },
            ..Default::default()
        }
    }
}

/// Track row style with flat brightness steps by default and frosted active wash in Glass mode.
pub fn glass_track_row_style_striped(
    theme: &Theme,
    status: button::Status,
    active: bool,
    striped: bool,
) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    let dark = is_dark(theme);
    let accent = accent_color_for(theme);

    if !is_glass_enabled() {
        let bg = if active {
            Color::from_rgba(accent.r, accent.g, accent.b, if dark { 0.14 } else { 0.09 })
        } else if hovered {
            token_surface_hover(theme)
        } else if striped {
            if dark {
                Color::from_rgba(1.0, 1.0, 1.0, 0.02)
            } else {
                Color::from_rgba(0.0, 0.0, 0.0, 0.02)
            }
        } else {
            Color::TRANSPARENT
        };
        return button::Style {
            background: Some(Background::Color(bg)),
            text_color: primary_text_color(theme),
            border: Border {
                radius: 10.0.into(),
                width: if active { 1.0 } else { 0.0 },
                color: if active {
                    Color::from_rgba(accent.r, accent.g, accent.b, 0.30)
                } else {
                    Color::TRANSPARENT
                },
            },
            shadow: Shadow::default(),
        };
    }

    let (bg, border_color) = if active {
        (
            Some(vertical_glass_gradient(
                Color::from_rgba(accent.r, accent.g, accent.b, if dark { 0.15 } else { 0.12 }),
                Color::from_rgba(0.980, 0.345, 0.416, if dark { 0.08 } else { 0.06 }),
            )),
            Color::from_rgba(accent.r, accent.g, accent.b, if dark { 0.26 } else { 0.30 }),
        )
    } else if hovered {
        (
            Some(Background::Color(if dark {
                Color::from_rgba(1.0, 1.0, 1.0, 0.065)
            } else {
                Color::from_rgba(1.0, 1.0, 1.0, 0.85)
            })),
            Color::from_rgba(1.0, 1.0, 1.0, if dark { 0.08 } else { 0.90 }),
        )
    } else if striped {
        (
            Some(Background::Color(if dark {
                Color::from_rgba(1.0, 1.0, 1.0, 0.018)
            } else {
                Color::from_rgba(0.0, 0.0, 0.0, 0.022)
            })),
            Color::TRANSPARENT,
        )
    } else {
        (
            Some(Background::Color(Color::TRANSPARENT)),
            Color::TRANSPARENT,
        )
    };

    button::Style {
        background: bg,
        text_color: primary_text_color(theme),
        border: Border {
            radius: 10.0.into(),
            width: if active || hovered { 1.0 } else { 0.0 },
            color: border_color,
        },
        ..Default::default()
    }
}

/// Default track row highlight without zebra striping.
pub fn glass_track_row_style(theme: &Theme, status: button::Status, active: bool) -> button::Style {
    glass_track_row_style_striped(theme, status, active, false)
}

/// Clickable track metadata pill button in the floating bottom dock.
pub fn flat_dock_info_style(theme: &Theme, status: button::Status) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        background: Some(Background::Color(if hovered {
            if is_dark(theme) {
                Color::from_rgba(1.0, 1.0, 1.0, 0.09)
            } else {
                Color::from_rgba(1.0, 0.216, 0.373, 0.09)
            }
        } else {
            Color::TRANSPARENT
        })),
        text_color: primary_text_color(theme),
        border: Border {
            radius: 14.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Search / manual-cookie input field with crimson focus ring (`#FF375F`).
pub fn glass_search_input_style(theme: &Theme, status: text_input::Status) -> text_input::Style {
    let dark = is_dark(theme);
    let focused = matches!(status, text_input::Status::Focused);
    let hovered = matches!(status, text_input::Status::Hovered);
    text_input::Style {
        background: vertical_glass_gradient(
            if dark {
                Color::from_rgba(0.18, 0.18, 0.195, 0.94)
            } else {
                Color::from_rgba(1.0, 1.0, 1.0, 0.94)
            },
            if dark {
                Color::from_rgba(0.15, 0.15, 0.165, 0.90)
            } else {
                Color::from_rgba(0.96, 0.965, 0.98, 0.88)
            },
        ),
        border: Border {
            radius: 12.0.into(),
            width: if focused { 1.5 } else { 1.0 },
            color: if focused {
                accent_color()
            } else if hovered {
                Color::from_rgba(1.0, 1.0, 1.0, if dark { 0.22 } else { 0.9 })
            } else {
                Color::from_rgba(1.0, 1.0, 1.0, if dark { 0.11 } else { 0.78 })
            },
        },
        icon: if focused {
            accent_color()
        } else {
            muted_text_color(theme)
        },
        placeholder: muted_text_color(theme),
        value: primary_text_color(theme),
        selection: Color::from_rgba(1.0, 0.216, 0.373, 0.32),
    }
}

/// Slim Apple Music progress / volume slider style.
pub fn glass_slider_style(
    theme: &Theme,
    status: slider::Status,
    overlay_mode: bool,
) -> slider::Style {
    let active_handle = matches!(status, slider::Status::Hovered | slider::Status::Dragged);
    let dark = overlay_mode || is_dark(theme);
    let track_bg = if dark {
        Color::from_rgba(1.0, 1.0, 1.0, 0.18)
    } else {
        Color::from_rgba(0.20, 0.22, 0.28, 0.16)
    };
    let active_fill = if overlay_mode {
        Color::from_rgba(1.0, 1.0, 1.0, 0.88)
    } else {
        accent_color()
    };

    slider::Style {
        rail: slider::Rail {
            backgrounds: (Background::Color(active_fill), Background::Color(track_bg)),
            width: if active_handle { 5.0 } else { 3.5 },
            border: Border {
                radius: 999.0.into(),
                ..Default::default()
            },
        },
        handle: slider::Handle {
            shape: slider::HandleShape::Circle {
                radius: if active_handle { 6.5 } else { 4.5 },
            },
            background: Background::Color(Color::WHITE),
            border_width: 1.0,
            border_color: if overlay_mode {
                Color::from_rgba(1.0, 1.0, 1.0, 0.65)
            } else {
                Color::from_rgba(1.0, 0.216, 0.373, 0.55)
            },
        },
    }
}

/// Slim translucent scrollbar rail matching Appletify.
pub fn glass_scrollable_style(theme: &Theme, _status: scrollable::Status) -> scrollable::Style {
    let dark = is_dark(theme);
    let rail = scrollable::Rail {
        background: None,
        border: Border::default(),
        scroller: scrollable::Scroller {
            color: Color::from_rgba(
                if dark { 1.0 } else { 0.32 },
                if dark { 1.0 } else { 0.34 },
                if dark { 1.0 } else { 0.40 },
                if dark { 0.22 } else { 0.26 },
            ),
            border: Border {
                radius: 999.0.into(),
                ..Default::default()
            },
        },
    };
    scrollable::Style {
        container: container::Style::default(),
        vertical_rail: rail,
        horizontal_rail: rail,
        gap: None,
    }
}

/// Elevated translucent sheet for the right lyrics/queue panel in Now Playing.
pub fn glass_now_playing_sheet_style(reveal: f32) -> container::Style {
    container::Style {
        background: Some(vertical_glass_gradient(
            Color::from_rgba(1.0, 1.0, 1.0, 0.115 * reveal),
            Color::from_rgba(0.14, 0.14, 0.16, 0.22 * reveal),
        )),
        border: Border {
            radius: 22.0.into(),
            width: 1.0,
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.18 * reveal),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.38 * reveal),
            offset: Vector::new(0.0, 14.0),
            blur_radius: 34.0,
        },
        ..Default::default()
    }
}

/// Specular capsule pill buttons for the Now Playing backdrop overlay.
pub fn glass_overlay_pill_style(
    _theme: &Theme,
    status: button::Status,
    active: bool,
    reveal: f32,
) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    if active {
        return button::Style {
            background: Some(diagonal_accent_gradient(
                Color::from_rgba(1.0, 0.216, 0.373, 0.72 * reveal),
                Color::from_rgba(0.980, 0.345, 0.416, 0.56 * reveal),
            )),
            text_color: Color::from_rgba(1.0, 1.0, 1.0, 0.99 * reveal),
            border: Border {
                radius: 999.0.into(),
                width: 1.0,
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.42 * reveal),
            },
            ..Default::default()
        };
    }

    let (top_a, bot_a, rim_a) = if hovered {
        (0.24, 0.14, 0.28)
    } else {
        (0.14, 0.07, 0.16)
    };
    button::Style {
        background: Some(vertical_glass_gradient(
            Color::from_rgba(1.0, 1.0, 1.0, top_a * reveal),
            Color::from_rgba(0.92, 0.95, 1.0, bot_a * reveal),
        )),
        text_color: Color::from_rgba(1.0, 1.0, 1.0, 0.98 * reveal),
        border: Border {
            radius: 999.0.into(),
            width: 1.0,
            color: Color::from_rgba(1.0, 1.0, 1.0, rim_a * reveal),
        },
        ..Default::default()
    }
}

/// Compact charcoal glass shell for the floating Mini Player window.
pub fn glass_mini_shell_style(theme: &Theme) -> container::Style {
    if is_dark(theme) {
        container::Style {
            background: Some(vertical_glass_gradient(
                Color::from_rgb(0.145, 0.145, 0.158),
                Color::from_rgb(0.105, 0.105, 0.115),
            )),
            border: Border {
                radius: 18.0.into(),
                width: 1.0,
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.15),
            },
            text_color: Some(primary_text_color(theme)),
            ..Default::default()
        }
    } else {
        container::Style {
            background: Some(vertical_glass_gradient(
                Color::from_rgb(0.975, 0.978, 0.99),
                Color::from_rgb(0.93, 0.935, 0.955),
            )),
            border: Border {
                radius: 18.0.into(),
                width: 1.0,
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.10),
            },
            text_color: Some(primary_text_color(theme)),
            ..Default::default()
        }
    }
}

/// Thumbnail / cover placeholder charcoal-crimson glass frame.
pub fn glass_placeholder_style(theme: &Theme, radius: f32) -> container::Style {
    container::Style {
        background: Some(vertical_glass_gradient(
            Color::from_rgba(1.0, 0.216, 0.373, if is_dark(theme) { 0.18 } else { 0.14 }),
            Color::from_rgba(0.16, 0.16, 0.18, if is_dark(theme) { 0.55 } else { 0.12 }),
        )),
        border: Border {
            radius: radius.into(),
            width: 1.0,
            color: Color::from_rgba(1.0, 1.0, 1.0, if is_dark(theme) { 0.12 } else { 0.65 }),
        },
        ..Default::default()
    }
}

/// Crisp 1px vertical/horizontal separator matching Appletify (`hsl(0deg 0% 100% / 8%)`).
pub fn hairline_divider_color(theme: &Theme) -> Color {
    if is_dark(theme) {
        Color::from_rgba(1.0, 1.0, 1.0, 0.08)
    } else {
        Color::from_rgba(0.0, 0.0, 0.0, 0.09)
    }
}

pub const DOCK_COVER_SIZE: f32 = 64.0;
pub const DOCK_ICON_SIZE: f32 = 32.0;
pub const DOCK_PLAY_SIZE: f32 = 44.0;
pub const DOCK_SEEK_HEIGHT: f32 = 12.0;
pub const NOW_PLAYING_COVER_MAX: f32 = 480.0;

/// Full-width bottom surface, tinted by the current artwork in Glass mode.
pub fn player_dock_style(theme: &Theme, palette: DynamicPalette) -> container::Style {
    let background = if is_glass_enabled() {
        let (base, mix) = if is_dark(theme) {
            ((0.09, 0.09, 0.11), 0.34)
        } else {
            ((0.98, 0.98, 0.99), 0.11)
        };
        vertical_glass_gradient(
            blend_rgb(base, palette.primary, mix),
            blend_rgb(base, palette.secondary, mix),
        )
    } else {
        Background::Color(token_surface(theme))
    };
    container::Style {
        background: Some(background),
        border: Border {
            radius: 14.0.into(),
            ..Default::default()
        },
        text_color: Some(primary_text_color(theme)),
        ..Default::default()
    }
}

/// Thin dock edge rail with a thumb revealed only during interaction.
pub fn player_dock_seek_style(theme: &Theme, status: slider::Status) -> slider::Style {
    let mut style = glass_slider_style(theme, status, false);
    let interacting = matches!(status, slider::Status::Hovered | slider::Status::Dragged);
    style.rail.width = if interacting { 4.0 } else { 3.0 };
    if !interacting {
        style.handle.shape = slider::HandleShape::Circle { radius: 0.0 };
        style.handle.border_width = 0.0;
    }
    style
}

/// Edge-to-edge left sidebar (`surface #18181B` dark / `#FFFFFF` light in Flat mode).
pub fn apple_sidebar_flat_style(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(if !is_glass_enabled() {
            token_surface(theme)
        } else if is_dark(theme) {
            Color::from_rgb(0.055, 0.055, 0.071)
        } else {
            Color::from_rgb(0.941, 0.945, 0.965)
        })),
        text_color: Some(primary_text_color(theme)),
        ..Default::default()
    }
}

/// Edge-to-edge collapsible right Up Next drawer (`surface #18181B` dark / `#FFFFFF` light in Flat mode).
pub fn apple_right_drawer_style(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(if !is_glass_enabled() {
            token_surface(theme)
        } else if is_dark(theme) {
            Color::from_rgb(0.067, 0.067, 0.086)
        } else {
            Color::from_rgb(0.957, 0.961, 0.976)
        })),
        text_color: Some(primary_text_color(theme)),
        ..Default::default()
    }
}

/// Clean Apple Music top-bar icon button (transparent normally, subtle frosted hover).
pub fn apple_transport_icon_btn_style(
    theme: &Theme,
    status: button::Status,
    active: bool,
) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    let dark = is_dark(theme);
    let bg = if hovered {
        Some(Background::Color(if dark {
            Color::from_rgba(1.0, 1.0, 1.0, 0.11)
        } else {
            Color::from_rgba(0.0, 0.0, 0.0, 0.07)
        }))
    } else if active {
        Some(Background::Color(Color::from_rgba(1.0, 0.216, 0.373, 0.14)))
    } else {
        Some(Background::Color(Color::TRANSPARENT))
    };

    button::Style {
        background: bg,
        text_color: if active {
            accent_color()
        } else {
            primary_text_color(theme)
        },
        border: Border {
            radius: 8.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Segmented control pill inside the Right Drawer header (`Tiếp theo` | `Lời bài hát`).
pub fn apple_segmented_pill_style(
    theme: &Theme,
    status: button::Status,
    active: bool,
) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    let dark = is_dark(theme);
    let bg = if active {
        if dark {
            Color::from_rgb(0.24, 0.24, 0.265)
        } else {
            Color::WHITE
        }
    } else if hovered {
        if dark {
            Color::from_rgba(1.0, 1.0, 1.0, 0.06)
        } else {
            Color::from_rgba(0.0, 0.0, 0.0, 0.04)
        }
    } else {
        Color::TRANSPARENT
    };

    button::Style {
        background: Some(Background::Color(bg)),
        text_color: if active {
            primary_text_color(theme)
        } else {
            muted_text_color(theme)
        },
        border: Border {
            radius: 7.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Floating frosted dark pill dock at bottom-right of Better Lyrics view.
pub fn better_lyrics_dock_style(reveal: f32) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color::from_rgba(
            0.10,
            0.09,
            0.11,
            0.80 * reveal,
        ))),
        border: Border {
            radius: 14.0.into(),
            width: 1.0,
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.15 * reveal),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.44 * reveal),
            offset: Vector::new(0.0, 10.0),
            blur_radius: 26.0,
        },
        ..Default::default()
    }
}

/// Upward frosted floating card for Better Lyrics provider dropdown / customization menu.
pub fn better_lyrics_menu_style(reveal: f32) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color::from_rgba(
            0.14,
            0.125,
            0.145,
            0.96 * reveal,
        ))),
        border: Border {
            radius: 14.0.into(),
            width: 1.0,
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.14 * reveal),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.52 * reveal),
            offset: Vector::new(0.0, 12.0),
            blur_radius: 30.0,
        },
        ..Default::default()
    }
}

/// Row button inside Better Lyrics provider dropdown menu with warm gold-amber active highlight.
pub fn better_lyrics_menu_item_style(
    status: button::Status,
    selected: bool,
    reveal: f32,
) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    if selected {
        button::Style {
            background: Some(Background::Color(Color::from_rgba(
                0.95,
                0.82,
                0.56,
                0.18 * reveal,
            ))),
            text_color: Color::from_rgba(0.96, 0.84, 0.58, 0.98 * reveal),
            border: Border {
                radius: 9.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    } else {
        button::Style {
            background: Some(Background::Color(Color::from_rgba(
                1.0,
                1.0,
                1.0,
                if hovered { 0.10 * reveal } else { 0.0 },
            ))),
            text_color: Color::from_rgba(0.96, 0.96, 0.98, 0.95 * reveal),
            border: Border {
                radius: 9.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

/// Compact button inside the Better Lyrics floating control dock.
pub fn better_lyrics_dock_btn_style(
    status: button::Status,
    active: bool,
    reveal: f32,
) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    let bg = if active {
        Color::from_rgba(0.95, 0.82, 0.56, 0.18 * reveal)
    } else if hovered {
        Color::from_rgba(1.0, 1.0, 1.0, 0.11 * reveal)
    } else {
        Color::TRANSPARENT
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: if active {
            Color::from_rgba(0.96, 0.84, 0.58, 0.98 * reveal)
        } else {
            Color::from_rgba(0.96, 0.96, 0.98, 0.94 * reveal)
        },
        border: Border {
            radius: 8.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Top/bottom vertical edge shading gradient that softens scrolling lyrics borders.
pub fn lyrics_edge_shade_style(top: Color, bottom: Color) -> container::Style {
    container::Style {
        background: Some(vertical_glass_gradient(top, bottom)),
        ..Default::default()
    }
}

/// Workspace backdrop: solid token `bg` in Flat mode (default), subtle palette wash in Glass mode.
pub fn dynamic_workspace_backdrop_style(
    theme: &Theme,
    palette: DynamicPalette,
) -> container::Style {
    if !is_glass_enabled() {
        return app_backdrop_style(theme);
    }
    let dark = is_dark(theme);
    let bg = if dark {
        let top = blend_rgb((0.075, 0.075, 0.092), palette.primary, 0.14);
        let mid = Color::from_rgb(0.075, 0.075, 0.092);
        let bot = Color::from_rgb(0.062, 0.062, 0.076);
        Background::Gradient(iced::Gradient::Linear(
            gradient::Linear::new(Radians(PI))
                .add_stop(0.0, top)
                .add_stop(0.42, mid)
                .add_stop(1.0, bot),
        ))
    } else {
        let top = blend_rgb((0.972, 0.975, 0.988), palette.primary, 0.08);
        let mid = Color::from_rgb(0.972, 0.975, 0.988);
        let bot = Color::from_rgb(0.955, 0.960, 0.976);
        Background::Gradient(iced::Gradient::Linear(
            gradient::Linear::new(Radians(PI))
                .add_stop(0.0, top)
                .add_stop(0.42, mid)
                .add_stop(1.0, bot),
        ))
    };
    container::Style {
        background: Some(bg),
        text_color: Some(primary_text_color(theme)),
        ..Default::default()
    }
}

/// Album / Artist / Playlist detail hero banner: flat `surface` by default, palette gradient in Glass mode.
pub fn dynamic_hero_style(theme: &Theme, palette: DynamicPalette) -> container::Style {
    if !is_glass_enabled() {
        return container::Style {
            background: Some(Background::Color(token_surface(theme))),
            border: Border {
                radius: 16.0.into(),
                width: 1.0,
                color: token_border(theme),
            },
            shadow: Shadow::default(),
            text_color: Some(primary_text_color(theme)),
        };
    }
    let dark = is_dark(theme);
    let (bg, border_color, shadow_alpha) = if dark {
        let top_left = blend_rgb((0.12, 0.12, 0.145), palette.primary, 0.28);
        let bot_right = blend_rgb((0.085, 0.085, 0.105), palette.secondary, 0.16);
        (
            Background::Gradient(iced::Gradient::Linear(
                gradient::Linear::new(Radians(PI * 0.78))
                    .add_stop(0.0, top_left)
                    .add_stop(1.0, bot_right),
            )),
            Color::from_rgba(1.0, 1.0, 1.0, 0.13),
            0.38,
        )
    } else {
        let top_left = blend_rgb((0.985, 0.988, 0.996), palette.primary, 0.14);
        let bot_right = blend_rgb((0.955, 0.960, 0.980), palette.secondary, 0.08);
        (
            Background::Gradient(iced::Gradient::Linear(
                gradient::Linear::new(Radians(PI * 0.78))
                    .add_stop(0.0, top_left)
                    .add_stop(1.0, bot_right),
            )),
            Color::from_rgba(0.0, 0.0, 0.0, 0.08),
            0.10,
        )
    };
    container::Style {
        background: Some(bg),
        border: Border {
            radius: 20.0.into(),
            width: 1.0,
            color: border_color,
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, shadow_alpha),
            offset: Vector::new(0.0, 12.0),
            blur_radius: 28.0,
        },
        text_color: Some(primary_text_color(theme)),
    }
}

/// High-contrast circular Play/Pause focal button in the bottom player dock.
pub fn play_circle_btn_style(theme: &Theme, status: button::Status) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    let dark = is_dark(theme);
    let bg = if dark {
        if hovered {
            Color::WHITE
        } else {
            Color::from_rgb(0.95, 0.955, 0.975)
        }
    } else if hovered {
        Color::from_rgb(0.06, 0.06, 0.08)
    } else {
        Color::from_rgb(0.11, 0.11, 0.14)
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: if dark {
            Color::from_rgb(0.08, 0.08, 0.10)
        } else {
            Color::WHITE
        },
        border: Border {
            radius: 999.0.into(),
            ..Default::default()
        },
        shadow: if is_glass_enabled() {
            Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, if dark { 0.34 } else { 0.18 }),
                offset: Vector::new(0.0, 3.0),
                blur_radius: if hovered { 14.0 } else { 10.0 },
            }
        } else {
            Shadow::default()
        },
    }
}

/// Circular accent icon-only primary button (`accentDefault` bg + `onAccent` fg).
pub fn icon_circle_accent_btn_style(theme: &Theme, status: button::Status) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    let accent = accent_color_for(theme);
    button::Style {
        background: Some(Background::Color(if hovered {
            accent_hover_color()
        } else {
            accent
        })),
        text_color: on_accent_color(theme),
        border: Border {
            radius: 999.0.into(),
            ..Default::default()
        },
        shadow: Shadow::default(),
    }
}

/// Categorized settings card container (`surface` flat by default, frosted card in Glass mode).
pub fn settings_card_style(theme: &Theme) -> container::Style {
    if !is_glass_enabled() {
        return container::Style {
            background: Some(Background::Color(token_surface(theme))),
            border: Border {
                radius: 14.0.into(),
                width: 1.0,
                color: token_border(theme),
            },
            shadow: Shadow::default(),
            text_color: Some(primary_text_color(theme)),
        };
    }
    container::Style {
        background: Some(Background::Color(if is_dark(theme) {
            Color::from_rgba(1.0, 1.0, 1.0, 0.045)
        } else {
            Color::from_rgba(1.0, 1.0, 1.0, 0.86)
        })),
        border: Border {
            radius: 16.0.into(),
            width: 1.0,
            color: token_border(theme),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, if is_dark(theme) { 0.24 } else { 0.07 }),
            offset: Vector::new(0.0, 6.0),
            blur_radius: 18.0,
        },
        text_color: Some(primary_text_color(theme)),
    }
}

/// Crimson icon tile for the YouRust sidebar brand mark (`Flat` avoids shadows).
pub fn brand_badge_style(theme: &Theme) -> container::Style {
    let accent = accent_color_for(theme);
    container::Style {
        background: Some(if is_glass_enabled() {
            diagonal_accent_gradient(accent, accent_deep_color())
        } else {
            Background::Color(accent)
        }),
        border: Border {
            radius: 10.0.into(),
            width: if is_glass_enabled() { 1.0 } else { 0.0 },
            color: Color::from_rgba(1.0, 1.0, 1.0, if is_dark(theme) { 0.22 } else { 0.35 }),
        },
        shadow: if is_glass_enabled() {
            Shadow {
                color: Color::from_rgba(accent.r, accent.g, accent.b, 0.32),
                offset: Vector::new(0.0, 4.0),
                blur_radius: 12.0,
            }
        } else {
            Shadow::default()
        },
        ..Default::default()
    }
}

/// Recessed pill tray wrapping segmented controls (`Bài đã thích | Lịch sử nghe`).
pub fn segmented_tray_style(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(if !is_glass_enabled() {
            token_bg(theme)
        } else if is_dark(theme) {
            Color::from_rgba(1.0, 1.0, 1.0, 0.05)
        } else {
            Color::from_rgba(0.0, 0.0, 0.0, 0.055)
        })),
        border: Border {
            radius: 11.0.into(),
            width: 1.0,
            color: token_border(theme),
        },
        ..Default::default()
    }
}

/// Clickable "ĐANG PHÁT" mini-card at the top of the Right Drawer (`Flat` uses `surfaceRaised`).
pub fn now_playing_mini_card_style(theme: &Theme, palette: DynamicPalette) -> button::Style {
    if !is_glass_enabled() {
        return button::Style {
            background: Some(Background::Color(token_surface_raised(theme))),
            text_color: primary_text_color(theme),
            border: Border {
                radius: 12.0.into(),
                width: 1.0,
                color: token_border(theme),
            },
            shadow: Shadow::default(),
        };
    }
    let dark = is_dark(theme);
    let bg = if dark {
        let c = blend_rgb((0.12, 0.12, 0.145), palette.primary, 0.18);
        Color::from_rgba(c.r, c.g, c.b, 0.94)
    } else {
        let c = blend_rgb((0.99, 0.99, 1.0), palette.primary, 0.10);
        Color::from_rgba(c.r, c.g, c.b, 0.96)
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: primary_text_color(theme),
        border: Border {
            radius: 14.0.into(),
            width: 1.0,
            color: if dark {
                Color::from_rgba(1.0, 1.0, 1.0, 0.12)
            } else {
                Color::from_rgba(0.0, 0.0, 0.0, 0.08)
            },
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, if dark { 0.28 } else { 0.08 }),
            offset: Vector::new(0.0, 6.0),
            blur_radius: 16.0,
        },
    }
}

/// Lightweight static tonal placeholder block (`0` timers/CPU) for loading states.
pub fn skeleton_block_style(theme: &Theme, radius: f32) -> container::Style {
    container::Style {
        background: Some(Background::Color(if !is_glass_enabled() {
            token_surface_raised(theme)
        } else if is_dark(theme) {
            Color::from_rgba(1.0, 1.0, 1.0, 0.06)
        } else {
            Color::from_rgba(0.0, 0.0, 0.0, 0.06)
        })),
        border: Border {
            radius: radius.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Centered card for empty, initial-search, or signed-out states (`surface` flat by default).
pub fn empty_state_card_style(theme: &Theme) -> container::Style {
    let dark = is_dark(theme);
    container::Style {
        background: Some(Background::Color(if !is_glass_enabled() {
            token_surface(theme)
        } else if dark {
            Color::from_rgba(1.0, 1.0, 1.0, 0.035)
        } else {
            Color::from_rgba(1.0, 1.0, 1.0, 0.80)
        })),
        border: Border {
            radius: 14.0.into(),
            width: 1.0,
            color: token_border(theme),
        },
        text_color: Some(primary_text_color(theme)),
        ..Default::default()
    }
}

/// Compact crimson-tinted pill badge for `ALBUM`, `PLAYLIST`, `NGHỆ SĨ` hero tags.
pub fn eyebrow_badge_style(theme: &Theme) -> container::Style {
    let accent = accent_color_for(theme);
    container::Style {
        background: Some(Background::Color(Color::from_rgba(
            accent.r,
            accent.g,
            accent.b,
            if is_dark(theme) { 0.16 } else { 0.11 },
        ))),
        border: Border {
            radius: 999.0.into(),
            width: 1.0,
            color: Color::from_rgba(accent.r, accent.g, accent.b, 0.36),
        },
        text_color: Some(accent),
        ..Default::default()
    }
}

/// Full-width bottom player bar (`Flat` uses crisp `token_surface`, frosted presets add subtle artwork tint).
pub fn bottom_player_bar_style(theme: &Theme, palette: DynamicPalette) -> container::Style {
    let bg = if !is_glass_enabled() {
        Background::Color(token_surface(theme))
    } else {
        let base = token_surface(theme);
        let mix = if is_dark(theme) { 0.20 } else { 0.08 };
        vertical_glass_gradient(
            blend_rgb((base.r, base.g, base.b), palette.primary, mix),
            blend_rgb((base.r, base.g, base.b), palette.secondary, mix * 0.75),
        )
    };
    container::Style {
        background: Some(bg),
        text_color: Some(primary_text_color(theme)),
        ..Default::default()
    }
}

/// Top window navigation strip above the workspace.
pub fn top_nav_bar_style(theme: &Theme) -> container::Style {
    let bg = if !is_glass_enabled() {
        Background::Color(token_bg(theme))
    } else {
        let base = token_bg(theme);
        Background::Color(Color::from_rgba(
            base.r,
            base.g,
            base.b,
            if is_dark(theme) { 0.92 } else { 0.95 },
        ))
    };
    container::Style {
        background: Some(bg),
        text_color: Some(primary_text_color(theme)),
        ..Default::default()
    }
}

/// Quick-command / `Ctrl+K` spotlight trigger pill in the top navigation bar.
pub fn command_trigger_btn_style(theme: &Theme, status: button::Status) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    let bg = if hovered {
        token_surface_hover(theme)
    } else {
        token_surface_raised(theme)
    };
    button::Style {
        background: Some(Background::Color(bg)),
        border: Border {
            radius: 999.0.into(),
            width: 1.0,
            color: if hovered {
                focus_ring_color(theme)
            } else {
                token_border(theme)
            },
        },
        text_color: muted_text_color(theme),
        ..Default::default()
    }
}

/// Frameless album/track shelf card: clean surface on idle, frosted lift on hover in Glass mode.
pub fn frameless_shelf_card_style(theme: &Theme, status: button::Status) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    let glass = is_glass_enabled();
    let radius = if active_app_theme() == AppTheme::Material3 {
        16.0
    } else {
        12.0
    };
    let background = hovered.then(|| {
        if glass {
            Background::Color(if is_dark(theme) {
                Color::from_rgba(1.0, 1.0, 1.0, 0.08)
            } else {
                Color::from_rgba(1.0, 1.0, 1.0, 0.72)
            })
        } else {
            Background::Color(token_surface_hover(theme))
        }
    });
    button::Style {
        background,
        border: Border {
            radius: radius.into(),
            width: if hovered && (glass || !is_dark(theme)) {
                1.0
            } else {
                0.0
            },
            color: if hovered {
                token_border(theme)
            } else {
                Color::TRANSPARENT
            },
        },
        shadow: if hovered && glass {
            Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, if is_dark(theme) { 0.28 } else { 0.09 }),
                offset: Vector::new(0.0, 8.0),
                blur_radius: 18.0,
            }
        } else {
            Shadow::default()
        },
        text_color: primary_text_color(theme),
    }
}

/// Circular floating utility button in the top corners of Now Playing.
pub fn now_playing_top_btn_style(
    theme: &Theme,
    status: button::Status,
    active: bool,
) -> button::Style {
    let accent = accent_color_for(theme);
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    let bg = if active {
        Color::from_rgba(accent.r, accent.g, accent.b, 0.24)
    } else if hovered {
        Color::from_rgba(1.0, 1.0, 1.0, if is_dark(theme) { 0.16 } else { 0.72 })
    } else {
        Color::from_rgba(1.0, 1.0, 1.0, if is_dark(theme) { 0.08 } else { 0.48 })
    };
    button::Style {
        background: Some(Background::Color(bg)),
        border: Border {
            radius: 999.0.into(),
            width: 1.0,
            color: if active {
                Color::from_rgba(accent.r, accent.g, accent.b, 0.55)
            } else {
                token_border(theme)
            },
        },
        text_color: if active {
            accent
        } else {
            primary_text_color(theme)
        },
        ..Default::default()
    }
}

/// Centered `Ctrl+K` command palette modal card.
pub fn command_palette_card_style(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(token_surface_raised(theme))),
        border: Border {
            radius: 16.0.into(),
            width: 1.0,
            color: token_border(theme),
        },
        shadow: if is_glass_enabled() {
            Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, if is_dark(theme) { 0.45 } else { 0.16 }),
                offset: Vector::new(0.0, 16.0),
                blur_radius: 36.0,
            }
        } else {
            Shadow::default()
        },
        text_color: Some(primary_text_color(theme)),
    }
}

/// Interactive visual card inside Settings' 7-theme gallery.
pub fn theme_preview_card_style(
    theme: &Theme,
    status: button::Status,
    selected: bool,
) -> button::Style {
    let accent = accent_color_for(theme);
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        background: Some(Background::Color(if selected {
            token_surface_raised(theme)
        } else if hovered {
            token_surface_hover(theme)
        } else {
            token_surface(theme)
        })),
        border: Border {
            radius: 12.0.into(),
            width: if selected { 2.0 } else { 1.0 },
            color: if selected {
                accent
            } else if hovered {
                Color::from_rgba(accent.r, accent.g, accent.b, 0.55)
            } else {
                token_border(theme)
            },
        },
        text_color: primary_text_color(theme),
        ..Default::default()
    }
}

/// Razor-thin full-width seek bar sitting along the top edge of the bottom player bar.
pub fn slim_seek_slider_style(theme: &Theme, status: slider::Status) -> slider::Style {
    let accent = accent_color_for(theme);
    let interacting = matches!(status, slider::Status::Hovered | slider::Status::Dragged);
    let unfilled = if is_dark(theme) {
        Color::from_rgba(1.0, 1.0, 1.0, 0.14)
    } else {
        Color::from_rgba(0.0, 0.0, 0.0, 0.12)
    };
    slider::Style {
        rail: slider::Rail {
            backgrounds: (Background::Color(accent), Background::Color(unfilled)),
            width: if interacting { 5.0 } else { 3.0 },
            border: Border {
                radius: 0.0.into(),
                ..Default::default()
            },
        },
        handle: slider::Handle {
            shape: slider::HandleShape::Circle {
                radius: if interacting { 6.0 } else { 0.0 },
            },
            background: Background::Color(accent),
            border_color: on_accent_color(theme),
            border_width: if interacting { 1.5 } else { 0.0 },
        },
    }
}

/// Vertical rounded bar for the bottom Now Playing audio visualizer.
pub fn visualizer_bar_style(theme: &Theme, color: Color) -> container::Style {
    let _ = theme;
    container::Style {
        background: Some(Background::Color(color)),
        border: Border {
            radius: 3.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Circular default account avatar button in the top-right title bar (matching `ytm-rs`).
pub fn avatar_circle_btn_style(
    theme: &Theme,
    status: button::Status,
    signed_in: bool,
) -> button::Style {
    let accent = accent_color_for(theme);
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    let bg = if hovered {
        token_surface_hover(theme)
    } else if signed_in {
        Color::from_rgba(accent.r, accent.g, accent.b, 0.20)
    } else if is_dark(theme) {
        Color::from_rgba(1.0, 1.0, 1.0, 0.10)
    } else {
        Color::from_rgba(0.0, 0.0, 0.0, 0.06)
    };
    button::Style {
        background: Some(Background::Color(bg)),
        border: Border {
            radius: 999.0.into(),
            width: 1.0,
            color: if hovered {
                focus_ring_color(theme)
            } else if signed_in {
                Color::from_rgba(accent.r, accent.g, accent.b, 0.55)
            } else {
                token_border(theme)
            },
        },
        text_color: if signed_in {
            accent
        } else {
            primary_text_color(theme)
        },
        ..Default::default()
    }
}

/// Horizontal mood/category filter pill at the top of the Home page (`ytm-rs` hero style).
pub fn mood_chip_btn_style(theme: &Theme, status: button::Status, active: bool) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    let accent = accent_color_for(theme);
    let bg = if active {
        accent
    } else if hovered {
        token_surface_hover(theme)
    } else if is_dark(theme) {
        Color::from_rgba(1.0, 1.0, 1.0, 0.09)
    } else {
        Color::from_rgba(0.0, 0.0, 0.0, 0.06)
    };
    button::Style {
        background: Some(Background::Color(bg)),
        border: Border {
            radius: 10.0.into(),
            width: 1.0,
            color: if active { accent } else { token_border(theme) },
        },
        text_color: if active {
            on_accent_color(theme)
        } else {
            primary_text_color(theme)
        },
        ..Default::default()
    }
}

/// Left vertical category tab button inside the dedicated Settings page.
pub fn settings_nav_btn_style(
    theme: &Theme,
    status: button::Status,
    active: bool,
) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    let accent = accent_color_for(theme);
    let bg = if active {
        Some(Background::Color(Color::from_rgba(
            accent.r,
            accent.g,
            accent.b,
            if is_dark(theme) { 0.18 } else { 0.12 },
        )))
    } else if hovered {
        Some(Background::Color(token_surface_hover(theme)))
    } else {
        None
    };
    button::Style {
        background: bg,
        border: Border {
            radius: 10.0.into(),
            width: if active { 1.0 } else { 0.0 },
            color: if active {
                Color::from_rgba(accent.r, accent.g, accent.b, 0.42)
            } else {
                Color::TRANSPARENT
            },
        },
        text_color: if active {
            accent
        } else {
            primary_text_color(theme)
        },
        ..Default::default()
    }
}

#[cfg(test)]
pub static TEST_THEME_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glass_styles_render_both_dark_and_light_themes() {
        let _guard = TEST_THEME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let palette = DynamicPalette::default_dark();
        for style in [SurfaceStyle::Flat, SurfaceStyle::Glass] {
            set_active_surface_style(style);
            for theme in [Theme::Dark, Theme::Light] {
                let _ = app_backdrop_style(&theme);
                let _ = glass_sidebar_style(&theme);
                let _ = glass_dock_style(&theme);
                let _ = glass_hero_style(&theme);
                let _ = glass_card_style(&theme, button::Status::Hovered);
                let _ = nav_pill_style(&theme, button::Status::Active, true);
                let _ = glass_action_pill_style(&theme, button::Status::Active, true);
                let _ = glass_track_row_style(&theme, button::Status::Hovered, true);
                let _ = glass_track_row_style_striped(&theme, button::Status::Active, false, true);
                let _ = glass_search_input_style(&theme, text_input::Status::Focused);
                let _ = glass_slider_style(&theme, slider::Status::Hovered, false);
                let _ = glass_slider_style(&theme, slider::Status::Dragged, true);
                let _ = glass_mini_shell_style(&theme);
                let _ = hairline_divider_color(&theme);
                let _ = player_dock_style(&theme, DynamicPalette::default_dark());
                let _ = player_dock_seek_style(&theme, slider::Status::Hovered);
                let _ = apple_sidebar_flat_style(&theme);
                let _ = apple_right_drawer_style(&theme);
                let _ = apple_transport_icon_btn_style(&theme, button::Status::Hovered, true);
                let _ = apple_segmented_pill_style(&theme, button::Status::Active, true);
                let _ = better_lyrics_dock_style(1.0);
                let _ = better_lyrics_menu_style(1.0);
                let _ = better_lyrics_menu_item_style(button::Status::Hovered, true, 1.0);
                let _ = better_lyrics_dock_btn_style(button::Status::Hovered, true, 1.0);
                let _ = lyrics_edge_shade_style(Color::BLACK, Color::TRANSPARENT);
                let _ = dynamic_workspace_backdrop_style(&theme, palette);
                let _ = dynamic_hero_style(&theme, palette);
                let _ = play_circle_btn_style(&theme, button::Status::Hovered);
                let _ = icon_circle_accent_btn_style(&theme, button::Status::Hovered);
                let _ = settings_card_style(&theme);
                let _ = brand_badge_style(&theme);
                let _ = segmented_tray_style(&theme);
                let _ = now_playing_mini_card_style(&theme, palette);
                let _ = skeleton_block_style(&theme, 12.0);
                let _ = empty_state_card_style(&theme);
                let _ = eyebrow_badge_style(&theme);
                let _ = bottom_player_bar_style(&theme, palette);
                let _ = top_nav_bar_style(&theme);
                let _ = command_trigger_btn_style(&theme, button::Status::Hovered);
                let _ = frameless_shelf_card_style(&theme, button::Status::Hovered);
                let _ = now_playing_top_btn_style(&theme, button::Status::Hovered, true);
                let _ = command_palette_card_style(&theme);
                let _ = theme_preview_card_style(&theme, button::Status::Active, true);
                let _ = slim_seek_slider_style(&theme, slider::Status::Hovered);
                let _ = visualizer_bar_style(&theme, accent_color_for(&theme));
                let _ = avatar_circle_btn_style(&theme, button::Status::Hovered, false);
                let _ = mood_chip_btn_style(&theme, button::Status::Active, true);
                let _ = settings_nav_btn_style(&theme, button::Status::Active, true);
            }
        }
        set_active_surface_style(SurfaceStyle::Glass);
    }

    #[test]
    fn shell_gradient_keeps_secondary_text_readable() {
        for theme in [Theme::Dark, Theme::Light] {
            for shade in [0.0, 1.0] {
                let extreme = crate::artwork::RgbColor::new(shade, shade, shade);
                let palette = DynamicPalette {
                    primary: extreme,
                    secondary: extreme,
                    tertiary: extreme,
                };
                let style = shell_backdrop_style(&theme, Some(palette));
                let Some(Background::Gradient(iced::Gradient::Linear(gradient))) = style.background
                else {
                    panic!("expected gradient");
                };
                for stop in gradient.stops.into_iter().flatten() {
                    assert!(contrast_ratio(muted_text_color(&theme), stop.color) >= 4.5);
                }
            }
        }
    }

    #[test]
    fn token_contrast_meets_wcag_aa_in_both_themes() {
        let _guard = TEST_THEME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for app_theme in AppTheme::ALL {
            set_active_app_theme(app_theme);
            for theme in [Theme::Dark, Theme::Light] {
                let bg = token_bg(&theme);
                let surface = token_surface(&theme);
                let text_primary = primary_text_color(&theme);
                let accent = accent_color_for(&theme);
                let on_accent = on_accent_color(&theme);
                let danger = danger_color(&theme);
                let on_danger = on_danger_color(&theme);
                let focus = focus_ring_color(&theme);

                assert!(
                    contrast_ratio(text_primary, bg) >= 4.5,
                    "primary/bg contrast failed for {app_theme:?} {theme:?}"
                );
                assert!(
                    contrast_ratio(text_primary, surface) >= 4.5,
                    "primary/surface contrast failed for {app_theme:?} {theme:?}"
                );
                assert!(
                    contrast_ratio(accent, bg) >= 4.5,
                    "accent/bg contrast failed for {app_theme:?} {theme:?}"
                );
                assert!(
                    contrast_ratio(on_accent, accent) >= 4.5,
                    "on_accent/accent contrast failed for {app_theme:?} {theme:?}"
                );
                assert!(contrast_ratio(on_danger, danger) >= 4.5);
                assert!(contrast_ratio(focus, bg) >= 3.0);
            }
        }
        set_active_app_theme(AppTheme::AppleMusic);
    }
}
