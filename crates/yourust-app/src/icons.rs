//! Crisp analytic-SDF vector icons rendered once per `(kind, tone)` into cached `image::Handle`s.
//! Eliminates Windows system-font glyph/tofu (`□`) issues for UI symbols with zero extra crates.

use iced::widget::image;
use iced::{ContentFit, Element, Theme};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

const ICON_PX: u32 = 48;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IconKind {
    ListenNow,
    Browse,
    Search,
    Library,
    Playlists,
    Queue,
    Lyrics,
    Play,
    Pause,
    Prev,
    Next,
    HeartOutline,
    HeartFilled,
    Volume,
    VolumeMuted,
    Person,
    Minimize,
    Maximize,
    Video,
    MusicNote,
    Radio,
    Mini,
    ChevronDown,
    ChevronLeft,
    ChevronRight,
    Back,
    Repeat,
    RepeatOff,
    RepeatOnce,
    Shuffle,
    Sparkles,
    MoreDots,
    Grip,
    Clock,
    Sliders,
    Settings,
    Refresh,
    Close,
    Sun,
    Moon,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IconTone {
    Light,
    Dark,
    Accent,
    MutedDark,
    MutedLight,
    ShellPlay,
    ShellFavorite,
}

impl IconTone {
    fn rgb(self) -> (u8, u8, u8) {
        match self {
            Self::Light => (248, 249, 253),
            Self::Dark => (28, 30, 38),
            Self::Accent => (255, 55, 95),
            Self::MutedDark => (166, 174, 190),
            Self::MutedLight => (96, 102, 118),
            Self::ShellPlay | Self::ShellFavorite => {
                let color = match self {
                    Self::ShellPlay => crate::theme_glass::shell_play_symbol(),
                    _ => crate::theme_glass::shell_favorite(),
                };
                (
                    (color.r * 255.0) as u8,
                    (color.g * 255.0) as u8,
                    (color.b * 255.0) as u8,
                )
            }
        }
    }
}

/// Picks a high-contrast foreground tone for standard light/dark UI widgets.
pub fn tone_for_theme(theme: &Theme, active: bool) -> IconTone {
    let dark = matches!(theme, Theme::Dark);
    if active {
        if dark {
            IconTone::Light
        } else {
            IconTone::Accent
        }
    } else if dark {
        IconTone::MutedDark
    } else {
        IconTone::Dark
    }
}

/// Renders an anti-aliased vector icon as an `iced` widget sized `size x size`.
pub fn icon<'a, M: 'a>(kind: IconKind, tone: IconTone, size: f32) -> Element<'a, M> {
    let handle = cached_icon_handle(kind, tone);
    image(handle)
        .width(size)
        .height(size)
        .content_fit(ContentFit::Contain)
        .into()
}

fn cached_icon_handle(kind: IconKind, tone: IconTone) -> image::Handle {
    static CACHE: OnceLock<Mutex<HashMap<(IconKind, IconTone), image::Handle>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = cache.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(existing) = guard.get(&(kind, tone)) {
        return existing.clone();
    }
    let rgba = render_icon_rgba(kind, tone, ICON_PX);
    let handle = image::Handle::from_rgba(ICON_PX, ICON_PX, rgba);
    guard.insert((kind, tone), handle.clone());
    handle
}

fn render_icon_rgba(kind: IconKind, tone: IconTone, px: u32) -> Vec<u8> {
    let mut rgba = vec![0u8; (px * px * 4) as usize];
    let (r, g, b) = tone.rgb();
    let aa_width = 2.2 / px as f32;

    for y in 0..px {
        let py = ((y as f32 + 0.5) / px as f32) * 2.0 - 1.0;
        for x in 0..px {
            let px_coord = ((x as f32 + 0.5) / px as f32) * 2.0 - 1.0;
            let sd = icon_sdf(kind, (px_coord, py));
            let alpha = (0.5 - sd / aa_width).clamp(0.0, 1.0);
            if alpha > 0.001 {
                let idx = ((y * px + x) * 4) as usize;
                rgba[idx] = r;
                rgba[idx + 1] = g;
                rgba[idx + 2] = b;
                rgba[idx + 3] = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    rgba
}

fn icon_sdf(kind: IconKind, p: (f32, f32)) -> f32 {
    match kind {
        IconKind::Play => sd_rounded_triangle(p, (-0.38, -0.52), (-0.38, 0.52), (0.56, 0.0), 0.06),
        IconKind::Pause => {
            let left = sd_round_box(p, (-0.28, 0.0), (0.13, 0.48), 0.06);
            let right = sd_round_box(p, (0.28, 0.0), (0.13, 0.48), 0.06);
            left.min(right)
        }
        IconKind::Prev => {
            let bar = sd_round_box(p, (-0.48, 0.0), (0.08, 0.44), 0.04);
            let tri = sd_rounded_triangle(p, (0.48, -0.44), (0.48, 0.44), (-0.32, 0.0), 0.05);
            bar.min(tri)
        }
        IconKind::Next => {
            let tri = sd_rounded_triangle(p, (-0.48, -0.44), (-0.48, 0.44), (0.32, 0.0), 0.05);
            let bar = sd_round_box(p, (0.48, 0.0), (0.08, 0.44), 0.04);
            tri.min(bar)
        }
        IconKind::Minimize => sd_segment(p, (-0.53, 0.0), (0.53, 0.0), 0.08),
        IconKind::Maximize => {
            let outside = sd_round_box(p, (0.0, 0.0), (0.57, 0.53), 0.10);
            let inside = sd_round_box(p, (0.0, 0.0), (0.42, 0.38), 0.04);
            outside.max(-inside)
        }
        IconKind::Person => {
            let head = sd_circle(p, (0.0, -0.33), 0.23).abs() - 0.075;
            let shoulder = sd_ellipse_tilted(p, (0.0, 0.54), 0.52, 0.44, 0.0).abs() - 0.075;
            head.min(shoulder.max(p.1 - 0.58))
        }
        IconKind::VolumeMuted => {
            let speaker = sd_round_box(p, (-0.49, 0.0), (0.10, 0.19), 0.05).min(
                sd_rounded_triangle(p, (-0.43, 0.0), (-0.01, -0.39), (-0.01, 0.39), 0.035),
            );
            let cross = sd_segment(p, (0.20, -0.20), (0.57, 0.20), 0.07).min(sd_segment(
                p,
                (0.20, 0.20),
                (0.57, -0.20),
                0.07,
            ));
            speaker.min(cross)
        }
        IconKind::ListenNow => {
            let roof_l = sd_segment(p, (0.0, -0.58), (-0.64, -0.02), 0.085);
            let roof_r = sd_segment(p, (0.0, -0.58), (0.64, -0.02), 0.085);
            let wall_l = sd_segment(p, (-0.46, -0.14), (-0.46, 0.56), 0.085);
            let wall_r = sd_segment(p, (0.46, -0.14), (0.46, 0.56), 0.085);
            let base = sd_segment(p, (-0.46, 0.56), (0.46, 0.56), 0.085);
            let door = sd_round_box(p, (0.0, 0.34), (0.14, 0.22), 0.06);
            roof_l
                .min(roof_r)
                .min(wall_l)
                .min(wall_r)
                .min(base)
                .min(door)
        }
        IconKind::Browse => {
            let c1 = sd_round_box(p, (-0.34, -0.34), (0.22, 0.22), 0.08);
            let c2 = sd_round_box(p, (0.34, -0.34), (0.22, 0.22), 0.08);
            let c3 = sd_round_box(p, (-0.34, 0.34), (0.22, 0.22), 0.08);
            let c4 = sd_round_box(p, (0.34, 0.34), (0.22, 0.22), 0.08);
            c1.min(c2).min(c3).min(c4)
        }
        IconKind::Search => {
            let ring = (sd_circle(p, (-0.14, -0.14), 0.42)).abs() - 0.09;
            let handle = sd_segment(p, (0.18, 0.18), (0.64, 0.64), 0.09);
            ring.min(handle)
        }
        IconKind::Library => {
            let front = sd_round_box(p, (0.0, 0.14), (0.56, 0.40), 0.10);
            let hole = sd_circle(p, (0.0, 0.14), 0.13);
            let card = front.max(-hole);
            let stack1 = sd_segment(p, (-0.42, -0.44), (0.42, -0.44), 0.06);
            let stack2 = sd_segment(p, (-0.28, -0.66), (0.28, -0.66), 0.055);
            card.min(stack1).min(stack2)
        }
        IconKind::Playlists => {
            let dot1 = sd_circle(p, (-0.54, -0.36), 0.09);
            let bar1 = sd_segment(p, (-0.28, -0.36), (0.58, -0.36), 0.075);
            let dot2 = sd_circle(p, (-0.54, 0.0), 0.09);
            let bar2 = sd_segment(p, (-0.28, 0.0), (0.58, 0.0), 0.075);
            let dot3 = sd_circle(p, (-0.54, 0.36), 0.09);
            let bar3 = sd_segment(p, (-0.28, 0.36), (0.38, 0.36), 0.075);
            dot1.min(bar1).min(dot2).min(bar2).min(dot3).min(bar3)
        }
        IconKind::Queue => {
            let bar1 = sd_segment(p, (-0.58, -0.38), (0.58, -0.38), 0.075);
            let bar2 = sd_segment(p, (-0.58, 0.0), (0.58, 0.0), 0.075);
            let bar3 = sd_segment(p, (-0.18, 0.38), (0.58, 0.38), 0.075);
            let tri = sd_rounded_triangle(p, (-0.58, 0.22), (-0.58, 0.54), (-0.32, 0.38), 0.03);
            bar1.min(bar2).min(bar3).min(tri)
        }
        IconKind::Lyrics => {
            let page = sd_round_box(p, (0.0, 0.0), (0.58, 0.66), 0.15).abs() - 0.075;
            let lines = sd_segment(p, (-0.29, -0.25), (0.27, -0.25), 0.065)
                .min(sd_segment(p, (-0.29, 0.0), (0.27, 0.0), 0.065))
                .min(sd_segment(p, (-0.29, 0.25), (0.06, 0.25), 0.065));
            page.min(lines)
        }
        IconKind::HeartFilled => sd_heart(p),
        IconKind::HeartOutline => sd_heart(p).abs() - 0.075,
        IconKind::Volume => {
            let body = sd_round_box(p, (-0.44, 0.0), (0.16, 0.20), 0.04);
            let cone = sd_rounded_triangle(p, (-0.42, -0.02), (-0.02, -0.50), (-0.02, 0.50), 0.04);
            let speaker = body.min(cone);
            let arc1 = if p.0 >= 0.05 && p.1.abs() <= 0.36 {
                (sd_circle(p, (-0.12, 0.0), 0.38)).abs() - 0.065
            } else {
                1.0
            };
            let arc2 = if p.0 >= 0.10 && p.1.abs() <= 0.56 {
                (sd_circle(p, (-0.12, 0.0), 0.64)).abs() - 0.065
            } else {
                1.0
            };
            speaker.min(arc1).min(arc2)
        }
        IconKind::Video => {
            let outer = sd_round_box(p, (0.0, 0.0), (0.72, 0.50), 0.14);
            let inner = sd_round_box(p, (0.0, 0.0), (0.56, 0.34), 0.06);
            let frame = outer.max(-inner);
            let tri = sd_rounded_triangle(p, (-0.16, -0.22), (-0.16, 0.22), (0.24, 0.0), 0.03);
            frame.min(tri)
        }
        IconKind::MusicNote => {
            let head = sd_ellipse_tilted(p, (-0.22, 0.42), 0.26, 0.19, -0.35);
            let stem = sd_segment(p, (-0.01, 0.38), (-0.01, -0.56), 0.075);
            let flag = sd_segment(p, (-0.01, -0.56), (0.48, -0.28), 0.085);
            head.min(stem).min(flag)
        }
        IconKind::Radio => {
            let dot = sd_circle(p, (0.0, 0.04), 0.14);
            let stem = sd_segment(p, (0.0, 0.10), (0.0, 0.64), 0.065);
            let side = p.0.abs() > 0.16 && p.1 <= 0.42;
            let arc1 = if side {
                (sd_circle(p, (0.0, 0.04), 0.40)).abs() - 0.065
            } else {
                1.0
            };
            let arc2 = if side {
                (sd_circle(p, (0.0, 0.04), 0.66)).abs() - 0.065
            } else {
                1.0
            };
            dot.min(stem).min(arc1).min(arc2)
        }
        IconKind::Mini => {
            let outer = sd_round_box(p, (0.0, 0.0), (0.70, 0.52), 0.12);
            let inner = sd_round_box(p, (0.0, 0.0), (0.54, 0.36), 0.05);
            let frame = outer.max(-inner);
            let pip = sd_round_box(p, (0.24, 0.16), (0.22, 0.16), 0.05);
            frame.min(pip)
        }
        IconKind::ChevronDown => {
            let s1 = sd_segment(p, (-0.48, -0.20), (0.0, 0.28), 0.095);
            let s2 = sd_segment(p, (0.0, 0.28), (0.48, -0.20), 0.095);
            s1.min(s2)
        }
        IconKind::ChevronLeft => {
            let s1 = sd_segment(p, (0.20, -0.46), (-0.28, 0.0), 0.095);
            let s2 = sd_segment(p, (-0.28, 0.0), (0.20, 0.46), 0.095);
            s1.min(s2)
        }
        IconKind::ChevronRight => {
            let s1 = sd_segment(p, (-0.20, -0.46), (0.28, 0.0), 0.095);
            let s2 = sd_segment(p, (0.28, 0.0), (-0.20, 0.46), 0.095);
            s1.min(s2)
        }
        IconKind::Back => {
            let s1 = sd_segment(p, (-0.42, 0.0), (0.04, -0.44), 0.09);
            let s2 = sd_segment(p, (-0.42, 0.0), (0.04, 0.44), 0.09);
            let shaft = sd_segment(p, (-0.36, 0.0), (0.54, 0.0), 0.085);
            s1.min(s2).min(shaft)
        }
        IconKind::Repeat => repeat_sdf(p),
        IconKind::RepeatOff => repeat_sdf(p)
            .max(-sd_segment(p, (-0.77, -0.70), (0.77, 0.70), 0.16))
            .min(sd_segment(p, (-0.77, -0.70), (0.77, 0.70), 0.065)),
        IconKind::RepeatOnce => {
            let digit = sd_segment(p, (0.62, -0.72), (0.72, -0.80), 0.043).min(sd_segment(
                p,
                (0.72, -0.80),
                (0.72, -0.57),
                0.043,
            ));
            let badge = sd_circle(p, (0.70, -0.68), 0.26).max(-digit);
            repeat_sdf(p).min(badge)
        }
        IconKind::Shuffle => {
            let rising = sd_segment(p, (-0.66, 0.55), (0.64, -0.55), 0.075);
            let falling = sd_segment(p, (-0.66, -0.55), (0.65, 0.55), 0.075);
            let gap = sd_segment(p, (-0.25, 0.22), (0.25, -0.22), 0.15);
            let tips = sd_segment(p, (0.32, -0.55), (0.65, -0.55), 0.075)
                .min(sd_segment(p, (0.65, -0.55), (0.65, -0.22), 0.075))
                .min(sd_segment(p, (0.32, 0.55), (0.65, 0.55), 0.075))
                .min(sd_segment(p, (0.65, 0.55), (0.65, 0.22), 0.075));
            rising.min(falling.max(-gap)).min(tips)
        }
        IconKind::Sparkles => {
            let ax = p.0.abs();
            let ay = p.1.abs();
            if ax + ay > 0.85 {
                ax + ay - 0.85
            } else {
                let d_main = (ax.sqrt() + ay.sqrt()) - 0.88;
                d_main * 0.45
            }
        }
        IconKind::MoreDots => {
            let d1 = sd_circle(p, (-0.46, 0.0), 0.145);
            let d2 = sd_circle(p, (0.0, 0.0), 0.145);
            let d3 = sd_circle(p, (0.46, 0.0), 0.145);
            d1.min(d2).min(d3)
        }
        IconKind::Grip => [-0.40, 0.0, 0.40]
            .into_iter()
            .flat_map(|y| [(-0.22, y), (0.22, y)])
            .map(|center| sd_circle(p, center, 0.10))
            .fold(f32::INFINITY, f32::min),
        IconKind::Clock => {
            let ring = (sd_circle(p, (0.0, 0.0), 0.66)).abs() - 0.085;
            let h1 = sd_segment(p, (0.0, 0.0), (0.0, -0.38), 0.075);
            let h2 = sd_segment(p, (0.0, 0.0), (0.30, 0.14), 0.075);
            ring.min(h1).min(h2)
        }
        IconKind::Sliders => {
            let r1 = sd_segment(p, (-0.64, -0.40), (0.64, -0.40), 0.065);
            let k1 = sd_circle(p, (-0.24, -0.40), 0.14);
            let r2 = sd_segment(p, (-0.64, 0.0), (0.64, 0.0), 0.065);
            let k2 = sd_circle(p, (0.26, 0.0), 0.14);
            let r3 = sd_segment(p, (-0.64, 0.40), (0.64, 0.40), 0.065);
            let k3 = sd_circle(p, (-0.14, 0.40), 0.14);
            r1.min(k1).min(r2).min(k2).min(r3).min(k3)
        }
        IconKind::Settings => {
            let ring = (sd_circle(p, (0.0, 0.0), 0.44)).abs() - 0.11;
            let hole = sd_circle(p, (0.0, 0.0), 0.22);
            let mut teeth = 1.0_f32;
            for i in 0..8 {
                let ang = (i as f32) * std::f32::consts::FRAC_PI_4;
                let (s, c) = ang.sin_cos();
                let t = sd_segment(p, (c * 0.48, s * 0.48), (c * 0.66, s * 0.66), 0.085);
                teeth = teeth.min(t);
            }
            ring.min(teeth).max(-hole)
        }
        IconKind::Refresh => {
            let arc = if !(p.0 > 0.15 && p.1 < -0.10) {
                (sd_circle(p, (0.0, 0.0), 0.56)).abs() - 0.085
            } else {
                1.0
            };
            let arrow = sd_rounded_triangle(p, (0.28, -0.68), (0.68, -0.34), (0.24, -0.22), 0.03);
            arc.min(arrow)
        }
        IconKind::Close => {
            let s1 = sd_segment(p, (-0.42, -0.42), (0.42, 0.42), 0.09);
            let s2 = sd_segment(p, (0.42, -0.42), (-0.42, 0.42), 0.09);
            s1.min(s2)
        }
        IconKind::Sun => {
            let disc = sd_circle(p, (0.0, 0.0), 0.30);
            let mut rays = 1.0_f32;
            for i in 0..8 {
                let ang = (i as f32) * std::f32::consts::FRAC_PI_4;
                let (s, c) = ang.sin_cos();
                let r = sd_segment(p, (c * 0.48, s * 0.48), (c * 0.68, s * 0.68), 0.065);
                rays = rays.min(r);
            }
            disc.min(rays)
        }
        IconKind::Moon => sd_circle(p, (0.0, 0.0), 0.56).max(-sd_circle(p, (0.24, -0.18), 0.48)),
    }
}

fn repeat_sdf(p: (f32, f32)) -> f32 {
    let arrow = |p| {
        sd_segment(p, (-0.59, 0.04), (-0.59, -0.18), 0.07)
            .min(sd_segment(p, (-0.59, -0.18), (-0.40, -0.37), 0.07))
            .min(sd_segment(p, (-0.40, -0.37), (0.57, -0.37), 0.07))
            .min(sd_segment(p, (0.57, -0.37), (0.33, -0.61), 0.07))
            .min(sd_segment(p, (0.57, -0.37), (0.33, -0.13), 0.07))
    };
    arrow(p).min(arrow((-p.0, -p.1)))
}

fn sd_circle(p: (f32, f32), c: (f32, f32), r: f32) -> f32 {
    (p.0 - c.0).hypot(p.1 - c.1) - r
}

fn sd_round_box(p: (f32, f32), c: (f32, f32), b: (f32, f32), r: f32) -> f32 {
    let qx = (p.0 - c.0).abs() - (b.0 - r);
    let qy = (p.1 - c.1).abs() - (b.1 - r);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

fn sd_segment(p: (f32, f32), a: (f32, f32), b: (f32, f32), r: f32) -> f32 {
    let pax = p.0 - a.0;
    let pay = p.1 - a.1;
    let bax = b.0 - a.0;
    let bay = b.1 - a.1;
    let denom = (bax * bax + bay * bay).max(1e-6);
    let h = ((pax * bax + pay * bay) / denom).clamp(0.0, 1.0);
    (pax - bax * h).hypot(pay - bay * h) - r
}

fn sd_rounded_triangle(
    p: (f32, f32),
    p0: (f32, f32),
    p1: (f32, f32),
    p2: (f32, f32),
    radius: f32,
) -> f32 {
    let e0 = (p1.0 - p0.0, p1.1 - p0.1);
    let e1 = (p2.0 - p1.0, p2.1 - p1.1);
    let e2 = (p0.0 - p2.0, p0.1 - p2.1);

    let v0 = (p.0 - p0.0, p.1 - p0.1);
    let v1 = (p.0 - p1.0, p.1 - p1.1);
    let v2 = (p.0 - p2.0, p.1 - p2.1);

    let pq0 = project_edge(v0, e0);
    let pq1 = project_edge(v1, e1);
    let pq2 = project_edge(v2, e2);

    let s = (e0.0 * e2.1 - e0.1 * e2.0).signum();
    let d0 = (
        pq0.0 * pq0.0 + pq0.1 * pq0.1,
        s * (v0.0 * e0.1 - v0.1 * e0.0),
    );
    let d1 = (
        pq1.0 * pq1.0 + pq1.1 * pq1.1,
        s * (v1.0 * e1.1 - v1.1 * e1.0),
    );
    let d2 = (
        pq2.0 * pq2.0 + pq2.1 * pq2.1,
        s * (v2.0 * e2.1 - v2.1 * e2.0),
    );

    let min_dist2 = d0.0.min(d1.0).min(d2.0);
    let min_sign = d0.1.min(d1.1).min(d2.1);
    let sd = -min_dist2.sqrt() * min_sign.signum();
    sd - radius
}

fn project_edge(v: (f32, f32), e: (f32, f32)) -> (f32, f32) {
    let denom = (e.0 * e.0 + e.1 * e.1).max(1e-6);
    let t = ((v.0 * e.0 + v.1 * e.1) / denom).clamp(0.0, 1.0);
    (v.0 - e.0 * t, v.1 - e.1 * t)
}

fn sd_ellipse_tilted(p: (f32, f32), c: (f32, f32), rx: f32, ry: f32, angle_rad: f32) -> f32 {
    let dx = p.0 - c.0;
    let dy = p.1 - c.1;
    let (s, cs) = angle_rad.sin_cos();
    let lx = dx * cs + dy * s;
    let ly = -dx * s + dy * cs;
    let nx = lx / rx;
    let ny = ly / ry;
    (nx.hypot(ny) - 1.0) * rx.min(ry)
}

fn sd_heart(p: (f32, f32)) -> f32 {
    // Classic normalized heart centered slightly vertically inside [-0.7, 0.7].
    let x = p.0.abs() * 1.48;
    let y = (-p.1 + 0.62) * 1.48;
    if y + x > 1.0 {
        ((x - 0.25).hypot(y - 0.75) - std::f32::consts::FRAC_1_SQRT_2 * 0.5) / 1.48
    } else {
        let d1 = (x - 0.0).hypot(y - 1.0);
        let t = (0.5 * (x + y)).max(0.0);
        let d2 = (x - t).hypot(y - t);
        (d1.min(d2) * (x - y).signum()) / 1.48
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_non_empty_antialiased_icons_for_all_kinds() {
        let all = [
            IconKind::ListenNow,
            IconKind::Browse,
            IconKind::Search,
            IconKind::Library,
            IconKind::Playlists,
            IconKind::Queue,
            IconKind::Lyrics,
            IconKind::Play,
            IconKind::Pause,
            IconKind::Prev,
            IconKind::Next,
            IconKind::HeartOutline,
            IconKind::HeartFilled,
            IconKind::Volume,
            IconKind::VolumeMuted,
            IconKind::Person,
            IconKind::Minimize,
            IconKind::Maximize,
            IconKind::Video,
            IconKind::MusicNote,
            IconKind::Radio,
            IconKind::Mini,
            IconKind::ChevronDown,
            IconKind::ChevronLeft,
            IconKind::ChevronRight,
            IconKind::Back,
            IconKind::Repeat,
            IconKind::RepeatOff,
            IconKind::RepeatOnce,
            IconKind::Shuffle,
            IconKind::Sparkles,
            IconKind::MoreDots,
            IconKind::Grip,
            IconKind::Clock,
            IconKind::Sliders,
            IconKind::Settings,
            IconKind::Refresh,
            IconKind::Close,
            IconKind::Sun,
            IconKind::Moon,
        ];
        for kind in all {
            let rgba = render_icon_rgba(kind, IconTone::Light, ICON_PX);
            assert_eq!(rgba.len(), (ICON_PX * ICON_PX * 4) as usize);
            let (chunks, _) = rgba.as_chunks::<4>();
            let lit_pixels = chunks.iter().filter(|px| px[3] > 180).count();
            assert!(
                lit_pixels > 25,
                "icon {kind:?} should render visible pixels (got {lit_pixels})"
            );
            assert_eq!(rgba[3], 0, "icon {kind:?} top-left corner must be clear");
        }
    }
}
