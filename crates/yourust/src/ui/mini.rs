//! The mini player: the same window, shrunk to a strip with the song, the transport and a
//! seek line, kept above other windows unless unpinned. Ctrl+M or the player bar's
//! button switches; the strip's expand button (or a double-click on it) switches back.
//!
//! Each mode keeps its own place: the full window goes back to exactly where it was
//! (maximized again if it was), and the strip reopens where it was last moved. Places
//! are kept in physical pixels with the monitor's scale, so they survive moving between
//! monitors with different scaling. Launching always opens the full window: closed in
//! the mini player, the app saves the full window's place for next time.
//!
//! The strip has its own close button on macOS and wherever the app draws the title bar.
//! With a system frame, the strip uses the system's close button.
//! Keeping on top is up to the window manager (Wayland has no way to ask).
//!
//! The card's top row has a lyrics button: its body then shows only the line being sung,
//! with the same word-by-word look as Now playing. The cover is the card's play/pause.

mod swipe;

use std::time::Duration;

use egui::{Color32, Pos2, Rect, Sense, Ui, Vec2, ViewportCommand, WindowLevel, pos2, vec2};
use serde::{Deserialize, Serialize};

use super::widgets::{self, icon_at, named, paint_cover, text_at};
use super::{Action, App, fmt_time, titlebar};
use crate::theme::{self, icon};

// Decisions that are easy to change.

/// The strip when first opened. It's as tall as its contents; the width goes from
/// `MIN_W` to `MAX_W` by its sides.
pub const SIZE: Vec2 = vec2(400.0, 112.0);
const MIN_W: f32 = 330.0;
const MAX_W: f32 = 720.0;
/// Kept above other windows until unpinned.
const PINNED_BY_DEFAULT: bool = true;
/// What the strip's × does.
const CLOSE: CloseButton = CloseButton::LikeFullWindow;
/// From the work area's corner, the first time.
const MARGIN: f32 = 16.0;
const RATING_ICON_SIZE: f32 = 17.0;
/// Unison's credit shows at least this long before a song's end (or its crossfade), even
/// when the last line is timed to the very end.
const CREDIT_SECS: f64 = 6.0;
/// The open pill's button that grows it into a card with more of the song: only where the
/// window can be clipped to a shape (Windows). Elsewhere a window big enough for the card
/// would take the clicks meant for what's around the pill.
const CARD: bool = cfg!(windows);
const PILL_MIN_W: f32 = 76.0;
const PILL_REST: f32 = 340.0;
const PILL_OPEN: f32 = 444.0;
const PILL_HEIGHT: f32 = 38.0;
const PILL_TWO_LINE_HEIGHT: f32 = 56.0;
/// Same width as the expanded Dynamic Island (444.0) with deeper room for original + translated/romanized lyrics.
const CARD_SIZE: Vec2 = vec2(PILL_OPEN, 448.0);
const CARD_RADIUS: f32 = 26.0;
/// Delay before leaving the card auto-collapses it to the pill, and hover delay on the pill.
const CARD_ENTER_GRACE: f64 = 0.55;
const CARD_LEAVE_DELAY: f64 = 0.05;
const PILL_HOVER_EXPAND_DELAY: f64 = 0.08;
/// Lucide padlock SVG paths rendered via `vector::lucide`.
const LOCK_PATH: &str = "M5 11H19A2 2 0 0 1 21 13V20A2 2 0 0 1 19 22H5A2 2 0 0 1 3 20V13A2 2 0 0 1 5 11ZM7 11V7A5 5 0 0 1 17 7V11";
const LOCK_OPEN_PATH: &str = "M5 11H19A2 2 0 0 1 21 13V20A2 2 0 0 1 19 22H5A2 2 0 0 1 3 20V13A2 2 0 0 1 5 11ZM7 11V7A5 5 0 0 1 16.9 6";
/// The pill's window: always big enough for the open pill, which is only painted as far
/// as it has grown, so hovering never has to resize a window. Just the pill's, so what
/// Windows snaps (and shows it snapping) is the pill.
const PILL_WINDOW: Vec2 = vec2(PILL_OPEN + 2.0, PILL_HEIGHT + 2.0);
/// The window while the card shows, or is on its way.
const CARD_WINDOW: Vec2 = vec2(PILL_WINDOW.x, CARD_SIZE.y + 2.0);
/// How far the window moves up for a card opening upwards, in points.
const CARD_TRAVEL: f32 = CARD_SIZE.y - PILL_HEIGHT;
/// Picture in picture: the mini player for a video, when first opened, and as small and
/// as big as it goes. In between it takes the video's shape (#104).
const VIDEO_SIZE: Vec2 = vec2(480.0, 270.0);
const VIDEO_MIN: Vec2 = vec2(240.0, 135.0);
const VIDEO_MAX: Vec2 = vec2(1280.0, 720.0);

/// How long the window keeps one size before it's put in the video's shape: a resize
/// the app can't follow (Wayland's, done by the desktop) is over by then. Windows keeps
/// the shape as it's dragged instead, as mpv does.
const SNAP_AFTER: f64 = 0.3;

/// The size in the video's shape (`ratio`, width over height) and within `min` and `max`,
/// keeping the width, or with `by_height` the height.
fn in_shape(ratio: f32, size: Vec2, by_height: bool, min: Vec2, max: Vec2) -> Vec2 {
    let lo = min.x.max(min.y * ratio);
    let hi = max.x.min(max.y * ratio).max(lo);
    let w = if by_height { size.y * ratio } else { size.x }.clamp(lo, hi);
    vec2(w, w / ratio)
}

/// Whether a resize from `from` to `to` was mostly of the height, so that's the side to keep.
fn height_led(from: Vec2, to: Vec2) -> bool {
    (to.y - from.y).abs() / from.y.max(1.0) > (to.x - from.x).abs() / from.x.max(1.0)
}

/// The window is being dragged or resized (Windows' own loop for it): not the moment
/// to change its size. Only Windows says.
static MOVING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(super) fn moving() -> bool {
    MOVING.load(std::sync::atomic::Ordering::Relaxed)
}

/// Picture in picture's shape for Windows, which keeps it while the edges are dragged:
/// the video's width over height, and the size limits, in physical pixels.
#[cfg(windows)]
static SHAPE: std::sync::Mutex<Option<(f32, Vec2, Vec2)>> = std::sync::Mutex::new(None);

/// The mini player is up and kept on top. Windows' Show desktop minimizes even windows
/// kept on top, so the window takes itself back then; only the user's own minimize counts.
static ON_TOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Keep the window above others or not, and say so to the window's own handling.
fn set_level(ctx: &egui::Context, on_top: bool) {
    ON_TOP.store(on_top, std::sync::atomic::Ordering::Relaxed);
    ctx.send_viewport_cmd(ViewportCommand::WindowLevel(if on_top {
        WindowLevel::AlwaysOnTop
    } else {
        WindowLevel::Normal
    }));
}

/// Keeps picture in picture in the video's shape while it's resized (Windows; elsewhere it
/// takes the shape once the resize is over), and a kept-on-top mini player on top.
#[cfg_attr(not(windows), allow(unused_variables))]
pub fn set_hwnd(hwnd: *mut std::ffi::c_void) {
    #[cfg(windows)]
    shape::init(hwnd);
}

#[cfg(windows)]
mod shape {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, Ordering};

    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetClientRect, GetWindowLongW, GetWindowRect, HWND_TOPMOST, IsIconic,
        PostMessageW, RegisterWindowMessageW, SC_MINIMIZE, SIZE_MINIMIZED, SW_SHOWNOACTIVATE,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos, ShowWindow, WM_ENTERSIZEMOVE,
        WM_EXITSIZEMOVE, WM_SIZE, WM_SIZING, WM_SYSCOMMAND, WM_WINDOWPOSCHANGED, WMSZ_BOTTOM,
        WMSZ_BOTTOMLEFT, WMSZ_LEFT, WMSZ_TOP, WMSZ_TOPLEFT, WMSZ_TOPRIGHT, WS_EX_TOPMOST,
    };
    use windows::core::w;

    /// The user minimized the window (its taskbar button, Win+Down, the window menu), which
    /// Windows asks for first. Show desktop doesn't.
    static ASKED: AtomicBool = AtomicBool::new(false);

    /// Posted to bring the window back (after Show desktop, or onto the top again) once
    /// Windows is done with what it's doing to it.
    fn restore_msg() -> u32 {
        static MSG: OnceLock<u32> = OnceLock::new();
        // SAFETY: a constant, NUL-terminated name.
        *MSG.get_or_init(|| unsafe { RegisterWindowMessageW(w!("ytm-rs mini player restore")) })
    }

    pub fn init(hwnd: *mut std::ffi::c_void) {
        restore_msg();
        // SAFETY: the app's own window, on the thread that made it; the subclass lives as
        // long as the window.
        if !unsafe { SetWindowSubclass(HWND(hwnd), Some(proc), 3, 0) }.as_bool() {
            log::warn!("picture in picture: couldn't subclass the window");
        }
    }

    unsafe extern "system" fn proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _: usize,
        _: usize,
    ) -> LRESULT {
        let on_top = super::ON_TOP.load(Ordering::Relaxed);
        match msg {
            WM_ENTERSIZEMOVE => super::MOVING.store(true, Ordering::Relaxed),
            WM_EXITSIZEMOVE => super::MOVING.store(false, Ordering::Relaxed),
            WM_SYSCOMMAND if wparam.0 as u32 & 0xFFF0 == SC_MINIMIZE => {
                ASKED.store(true, Ordering::Relaxed)
            }
            // Minimized without being asked: Show desktop (or minimize all). Back, without
            // taking the keyboard from what the user went to.
            WM_SIZE if wparam.0 as u32 == SIZE_MINIMIZED => {
                if !ASKED.swap(false, Ordering::Relaxed) && on_top {
                    log::info!(
                        "mini player: minimized by the system while kept on top, showing it again"
                    );
                    // SAFETY: the app's own window.
                    let _ =
                        unsafe { PostMessageW(Some(hwnd), restore_msg(), WPARAM(0), LPARAM(0)) };
                }
            }
            WM_SIZE => ASKED.store(false, Ordering::Relaxed),
            // Taken off the top by something else (the app's own unpin clears `ON_TOP` first):
            // back on top once Windows is done with this change.
            WM_WINDOWPOSCHANGED if on_top && !topmost(hwnd) => {
                log::info!("mini player: taken off the top while kept there, putting it back");
                // SAFETY: the app's own window.
                let _ = unsafe { PostMessageW(Some(hwnd), restore_msg(), WPARAM(0), LPARAM(0)) };
            }
            _ if msg == restore_msg() => {
                if on_top {
                    // SAFETY: the app's own window, on its thread.
                    unsafe {
                        if IsIconic(hwnd).as_bool() {
                            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                        }
                        if !topmost(hwnd) {
                            let _ = SetWindowPos(
                                hwnd,
                                Some(HWND_TOPMOST),
                                0,
                                0,
                                0,
                                0,
                                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                            );
                        }
                    }
                }
                return LRESULT(0);
            }
            _ => {}
        }
        // SAFETY: the window's own message, passed on as it came.
        let result = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
        let shape = *super::SHAPE.lock().unwrap();
        let Some((ratio, min, max)) = shape.filter(|_| msg == WM_SIZING) else {
            return result;
        };
        let (mut outer, mut inner) = (RECT::default(), RECT::default());
        // SAFETY: the app's own window; the rectangles are ours.
        if unsafe {
            GetWindowRect(hwnd, &mut outer).is_err() || GetClientRect(hwnd, &mut inner).is_err()
        } {
            return result;
        }
        // The frame around the inside, which the dragged rectangle includes.
        let fx = (outer.right - outer.left) - (inner.right - inner.left);
        let fy = (outer.bottom - outer.top) - (inner.bottom - inner.top);
        // SAFETY: for WM_SIZING, lparam points at the window's proposed rectangle.
        let r = unsafe { &mut *(lparam.0 as *mut RECT) };
        let edge = wparam.0 as u32;
        let size = egui::vec2(
            (r.right - r.left - fx) as f32,
            (r.bottom - r.top - fy) as f32,
        );
        // Like mpv: the top or bottom edge sets the height, any other the width.
        let fit = super::in_shape(
            ratio,
            size,
            edge == WMSZ_TOP || edge == WMSZ_BOTTOM,
            min,
            max,
        );
        let (w, h) = (fit.x.round() as i32 + fx, fit.y.round() as i32 + fy);
        // The edges across from the one dragged stay put.
        if matches!(edge, WMSZ_LEFT | WMSZ_TOPLEFT | WMSZ_BOTTOMLEFT) {
            r.left = r.right - w;
        } else {
            r.right = r.left + w;
        }
        if matches!(edge, WMSZ_TOP | WMSZ_TOPLEFT | WMSZ_TOPRIGHT) {
            r.top = r.bottom - h;
        } else {
            r.bottom = r.top + h;
        }
        LRESULT(1)
    }

    fn topmost(hwnd: HWND) -> bool {
        // SAFETY: a plain query on the app's own window.
        let ex = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) };
        ex as u32 & WS_EX_TOPMOST.0 != 0
    }
}

/// The mini player is the video (picture in picture): a video was on show when it opened.
static VIDEO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The mini player up, or last up, is the video.
pub fn video_active() -> bool {
    VIDEO.load(std::sync::atomic::Ordering::Relaxed)
}

/// The pill is this mini player: not when it's the video.
fn pill_now() -> bool {
    pill_active() && !video_active()
}

static PILL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// Liquid Glass floating mini player by default on OpenGL Windows builds.
/// Without a saved choice yet, defaults to `"pill"` (`true`) so Liquid Glass is active out of the box;
/// explicit `"strip"` switches back to the classic strip.
pub fn pill_saved(data_dir: &std::path::Path) -> bool {
    match std::fs::read_to_string(data_dir.join("mini_style")) {
        Ok(s) => s.trim() != "strip",
        Err(_) => true,
    }
}

pub fn save_pill(data_dir: &std::path::Path, on: bool) -> std::io::Result<()> {
    std::fs::write(
        data_dir.join("mini_style"),
        if on { "pill" } else { "strip" },
    )
}

/// Settle this run's style, before the window opens. Returns whether the window has to be
/// see-through, which only OpenGL's can be.
pub fn init_pill(data_dir: &std::path::Path, renderer: crate::renderer::Renderer) -> bool {
    let on = renderer == crate::renderer::Renderer::OpenGl && pill_saved(data_dir);
    let _ = PILL.set(on);
    on
}

/// This run's mini player is the pill.
pub fn pill_active() -> bool {
    *PILL.get_or_init(|| false)
}

/// At either screen edge, the pill opens toward the middle of the screen.
fn pill_rect_h(r: Rect, width: f32, height: f32, low: bool, alignment: f32) -> Rect {
    let left = egui::lerp(r.left() + 1.0..=r.right() - 1.0 - width, alignment);
    let top = if low {
        r.bottom() - 1.0 - height
    } else {
        r.top() + 1.0
    };
    Rect::from_min_size(pos2(left, top), vec2(width, height))
}

fn pill_rect(r: Rect, width: f32, low: bool, alignment: f32) -> Rect {
    pill_rect_h(r, width, PILL_HEIGHT, low, alignment)
}

/// The card in the window `r` (the card's window).
fn card_rect(r: Rect) -> Rect {
    Rect::from_min_size(
        pos2(r.right() - 1.0 - CARD_SIZE.x, r.top() + 1.0),
        CARD_SIZE,
    )
}

/// The window's shape around `rect` (points from the window's corner) with corners of
/// `radius`: left, top, right, bottom and corner diameter in pixels. A point past the
/// edge keeps it smooth.
fn region(rect: Rect, radius: f32, ppp: f32) -> (i32, i32, i32, i32, i32) {
    let r = rect.expand(1.0);
    let d = ((radius + 1.0) * 2.0 * ppp).ceil() as i32;
    (
        (r.left() * ppp).floor() as i32,
        (r.top() * ppp).floor() as i32,
        (r.right() * ppp).ceil() as i32,
        (r.bottom() * ppp).ceil() as i32,
        d,
    )
}

/// How far (whole pixels, so up and back down end where they began) the window moves up
/// for a card opening upwards.
fn travel(ppp: f32) -> f32 {
    (CARD_TRAVEL * ppp).round()
}

/// Where the mini player's place is saved: each style its own, as their sizes differ.
fn place_key() -> &'static str {
    if video_active() {
        VIDEO_KEY
    } else if pill_active() {
        "mini_pill_window"
    } else {
        "mini_window"
    }
}

const VIDEO_KEY: &str = "mini_video_window";

/// The mini player's size when first opened.
fn mini_size() -> Vec2 {
    if video_active() {
        VIDEO_SIZE
    } else if pill_active() {
        PILL_WINDOW
    } else {
        SIZE
    }
}

fn width_limits() -> (f32, f32) {
    if video_active() {
        (VIDEO_MIN.x, VIDEO_MAX.x)
    } else if pill_active() {
        (PILL_WINDOW.x, PILL_WINDOW.x)
    } else {
        (MIN_W, MAX_W)
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq)]
enum CloseButton {
    /// What the full window's × does: quit, or hide to the tray with "Close to tray".
    LikeFullWindow,
    /// Back to the full window (the expand button's job too).
    Expand,
}

/// Where a window was: its outer corner in physical pixels, its inner size in points,
/// and the monitor's scale and the app's zoom then (points are that big).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub scale: f32,
    #[serde(default = "unzoomed")]
    pub zoom: f32,
}

fn unzoomed() -> f32 {
    1.0
}

impl Place {
    /// The window's place now, once the platform has said. Wayland never tells apps
    /// where their windows are (nor lets them move them): there only the size counts.
    fn current(ctx: &egui::Context) -> Option<Place> {
        let ppp = ctx.pixels_per_point();
        let size = ctx.content_rect().size();
        let zoom = ctx.zoom_factor();
        ctx.input(|i| {
            let vp = i.viewport();
            let pos = vp.outer_rect.map_or(Pos2::ZERO, |r| r.min * ppp);
            Some(Place {
                x: pos.x,
                y: pos.y,
                w: size.x,
                h: size.y,
                scale: vp.native_pixels_per_point?,
                zoom,
            })
        })
    }

    fn size(&self) -> Vec2 {
        vec2(self.w, self.h)
    }

    /// Its size in points at the app's zoom now (it may have changed since).
    fn size_at(&self, zoom: f32) -> Vec2 {
        self.size() * (self.zoom / zoom)
    }

    /// The outer rectangle in physical pixels, given the frame around the inside (points).
    fn rect_px(&self, frame: Vec2) -> Rect {
        Rect::from_min_size(
            pos2(self.x, self.y),
            (self.size() + frame) * self.scale * self.zoom,
        )
    }

    /// eframe's saved-window format, so a launch after closing in the mini player opens
    /// the full window where it was.
    fn eframe_window(&self, maximized: bool) -> String {
        format!(
            "(normal_geometry:(outer_position_pixels:Some((x:{:?},y:{:?})),scale_factor:{:?},inner_size_points:(x:{:?},y:{:?})),fullscreen:false,maximized:{maximized})",
            self.x, self.y, self.scale, self.w, self.h
        )
    }
}

/// The strip's first place: the bottom right of `area` (physical pixels), clear of its
/// edges, for a window with `frame` (points) around its inside. A point is `scale`
/// times `zoom` pixels.
fn corner_place(area: Rect, frame: Vec2, scale: f32, zoom: f32) -> Place {
    let size = mini_size();
    let outer = (size + frame) * scale * zoom;
    let p = area.max - outer - Vec2::splat(MARGIN * scale);
    let p = p.max(area.min);
    Place {
        x: p.x.round(),
        y: p.y.round(),
        w: size.x,
        h: size.y,
        scale,
        zoom,
    }
}

/// A window `size` (points) in the middle of `area` (physical pixels), kept inside it.
fn centered(area: Rect, size: Vec2, frame: Vec2, scale: f32, zoom: f32) -> Place {
    let outer = (size + frame) * scale * zoom;
    let p = (area.center() - outer / 2.0).max(area.min);
    Place {
        x: p.x.round(),
        y: p.y.round(),
        w: size.x,
        h: size.y,
        scale,
        zoom,
    }
}

/// Below the full window's minimum size (points), with a little slack for rounding.
fn too_small(size: Vec2) -> bool {
    size.x < crate::MIN_SIZE[0] - 1.0 || size.y < crate::MIN_SIZE[1] - 1.0
}

/// The frame around the window's inside (points).
fn frame(ctx: &egui::Context) -> Vec2 {
    ctx.input(|i| {
        let vp = i.viewport();
        vp.outer_rect
            .zip(vp.inner_rect)
            .map_or(Vec2::ZERO, |(o, i)| o.size() - i.size())
    })
}

/// What the app can ask about the monitors (the system's; made up in tests).
#[derive(Clone, Copy)]
struct Screens {
    /// Whether some of a rectangle (physical pixels) is on a connected monitor.
    on_a_monitor: fn(Rect) -> bool,
    /// The window's monitor less the taskbar, in physical pixels.
    work_area: fn() -> Option<Rect>,
}

const SYSTEM: Screens = Screens {
    on_a_monitor: crate::fullscreen::on_a_monitor,
    work_area: crate::fullscreen::work_area,
};

/// A remembered strip size, within the limits (they may have changed since).
fn clamp_size(p: Place) -> Place {
    let (min, max) = width_limits();
    // The video's is any height in its limits; the others have one.
    let h = if video_active() {
        p.h.clamp(VIDEO_MIN.y, VIDEO_MAX.y)
    } else {
        mini_size().y
    };
    Place {
        w: p.w.clamp(min, max),
        h,
        ..p
    }
}

/// The inner size (points) for a window going to `target` at the app's zoom now. The full
/// window keeps its size in pixels; the mini player keeps its size in points, in its limits,
/// as its height is set in points. Kept in pixels, a strip saved at 100% came out short at
/// 125%, with the controls on the artists: Windows doesn't hold a window asked for a size
/// to its limits.
fn go_size(target: Place, zoom: f32, mini: bool) -> Vec2 {
    if mini {
        clamp_size(target).size()
    } else {
        target.size_at(zoom)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    /// Waiting for a maximized full window to come down, so its normal place is known.
    Unmaximize,
    /// Move and resize now.
    Resize,
    /// Moved onto a monitor with another scale: size it once the window has that scale.
    Rescale(Place),
    /// Waiting for the window to reach its new size (None: to be maximized) before the
    /// new layout shows.
    Settle(Option<Vec2>),
}

struct Switch {
    to_mini: bool,
    step: Step,
    since: f64,
    /// The window's size when it began.
    from: Vec2,
}

/// What to draw this frame.
#[derive(Clone, Copy, PartialEq)]
pub enum Layout {
    Full,
    Mini,
    /// Just the background: mid-switch, the window no longer fits the old layout and
    /// doesn't have the new one's size yet.
    Blank,
}

pub struct Mini {
    /// Activation behavior of the full macOS window, saved while showing the mini player.
    #[cfg(target_os = "macos")]
    full_prevents_activation: Option<bool>,
    swipe: swipe::Swipe,
    /// The strip is showing.
    on: bool,
    pub pinned: bool,
    #[cfg(target_os = "macos")]
    pub all_spaces: bool,
    /// The window's own desktop assignment, saved while the pinned mini player is on every Space.
    #[cfg(target_os = "macos")]
    full_spaces: Option<objc2_app_kit::NSWindowCollectionBehavior>,
    /// The card's lyrics button is on: its body is the lyrics.
    lyrics: bool,
    /// In lyrics mode, the card's top bar and player controls hide until it's pointed at.
    pub lyrics_autohide: bool,
    /// A two-finger swipe over it moves it to a screen corner, instead of scrolling.
    pub swipe_to_corner: bool,
    /// The card shows the song's cover art, dimmed, as its background.
    pub cover_bg: bool,
    /// The collapsed pill keeps its hover width while lyrics are showing.
    pub pill_extended: bool,
    /// How blurred the card's cover background is, 0–10 (0: sharp).
    pub cover_blur: f32,
    /// How visible the card's cover background is, in percent.
    pub cover_opacity: f32,
    /// How solid the pill's and the card's background is, in percent: lower, what's
    /// behind the window shows through it.
    pub pill_opacity: f32,
    /// The blurred cover texture currently made for the card's background.
    cover_tex: Option<(String, egui::TextureHandle)>,
    /// Hash key and cached Latin-only lyrics used by the collapsed pill.
    pill_lyric_key: u64,
    pill_lyric_lines: Option<crate::lyrics::Lyrics>,
    /// Previous/current normalized single-line text in the collapsed pill for in-place opacity crossfading.
    pill_line_prev: String,
    pill_line_cur: String,
    pill_line_at: f64,
    pill_lyric_words: Option<(u64, crate::lyrics::Line)>,
    /// The card's lyrics view, kept apart from Now playing's.
    lyric_view: super::karaoke::View,
    /// The frame key that view was laid out for, so another song starts afresh.
    lyric_key: u64,
    /// The full lyrics the card shows, credits cleared, for that song and source.
    lyric_lines: Option<crate::lyrics::Lyrics>,
    /// The line being sung's block height, for the card's one-line window.
    lyric_h: f32,
    /// The card is pinned open so moving the mouse outside won't collapse it to the pill.
    pub card_locked: bool,
    /// When the mini player entered (for initial grace period before auto-collapse).
    entered_at: f64,
    /// Whether the pointer has entered the card since mini player opened.
    hovered_since_enter: bool,
    /// Timestamp when the pointer left the expanded card (`None` while inside).
    card_leave_at: Option<f64>,
    /// Timestamp when the pointer started hovering the collapsed pill.
    pill_hover_at: Option<f64>,
    /// Spring state driving smooth morphing between dynamic pill and expanded card without OS window resizes.
    spring_w: f32,
    spring_h: f32,
    spring_r: f32,
    vel_w: f32,
    vel_h: f32,
    vel_r: f32,
    spring_last: f64,
    /// Hash & cached width of the current pill lyric/title text for dynamic capsule sizing.
    pill_text_sig: u64,
    pill_measured_w: f32,
    /// Collapsed pill is wrapped onto two balanced centered rows (`PILL_TWO_LINE_HEIGHT`).
    pill_two_lines: bool,
    /// Monitor-zone anchor for directional expand/collapse (`0.0` left, `0.5` center, `1.0` right; `anchor_low` opens up / collapses down).
    anchor_x: f32,
    anchor_low: bool,
    /// Last capsule/card shape already presented to OpenGL so expanding delays `SetWindowRgn` by 1 frame.
    last_painted_shape: Option<(Rect, f32)>,
    /// Last `outer_px.min` evaluated by `sync_screen_anchor` so lyric width changes never move the window.
    last_anchor_outer_px: Option<Pos2>,
    /// When the right-edge volume hint last showed (app time, s).
    volume_at: f64,
    /// When the card last had the pointer: its chrome shows while it does, and a moment
    /// after it leaves (app time, s).
    chrome_at: f64,
    /// The strip's (or the pill's) last place.
    place: Option<Place>,
    /// Picture in picture's.
    video_place: Option<Place>,
    /// The full window's, from before it shrank, and whether it was maximized.
    full: Option<(Place, bool)>,
    was_maximized: bool,
    switch: Option<Switch>,
    /// A switch asked for, started once the window is ready.
    wanted: Option<bool>,
    /// When the current layout appeared, for its fade-in.
    shown_at: f64,
    /// The window is hidden while the pill turns back into the full window, so the frame
    /// Windows gives it again never shows at the pill's size. Shown when the switch ends.
    cloaked: bool,
    /// The scale the size limits were last sent at: winit keeps them in pixels.
    limits_scale: Option<f32>,
    screens: Screens,
    /// The full window's normal place after coming back maximized, until it's restored down.
    restored_max: Option<Place>,
    /// The shape the window was last clipped to, for the pill.
    shape: Option<(i32, i32, i32, i32, i32)>,
    /// The pill has grown into its card.
    card: bool,
    /// The card opens upwards from the pill; else downwards. Chosen as it opens.
    up: bool,
    /// The window is the card's size (asked for, at least), from opening until it's shut.
    tall: bool,
    /// The window has moved up for a card opening upwards: the pill is at its bottom.
    lifted: bool,
    /// The window has reached the card's size since it was asked for (it may lose it).
    grown: bool,
    /// When the card was last asked for, so the second click of a double-click on More
    /// can't land on what has grown under the pointer.
    card_at: f64,
    /// The shown video's width over height, while picture in picture has one.
    pub video_shape: Option<f32>,
    /// Picture in picture's last size in the video's shape, to tell which side a resize changed.
    shaped: Option<Vec2>,
    /// The card's ⋮ as last drawn, so a right-click anywhere on the card can open its menu.
    menu_button: Option<egui::Id>,
    /// While the card's menu lists playlists to add a song to: that song (the one playing
    /// as it opened, not whichever plays by the click), and what's searched for.
    picking: Option<(crate::model::Track, String)>,
    /// The window's size, and since when it's had it.
    sized: Option<(Vec2, f64)>,
    /// A size the video's shape was asked for from, so a desktop that says no isn't asked again.
    asked_from: Option<Vec2>,
    /// A full window size below the minimum, since when it's had it, and whether it's been
    /// asked to grow from it (once).
    small: Option<(Vec2, f64, bool)>,
    /// The full window's place to save once it's been below the minimum (and whether it's
    /// maximized): eframe only notes the normal place when it saves, and keeps its last one
    /// while maximized, which would be the small one.
    repaired: Option<(Place, bool)>,
}

impl Mini {
    pub fn load(get: impl Fn(&str) -> Option<String>) -> Self {
        Mini {
            #[cfg(target_os = "macos")]
            full_prevents_activation: None,
            swipe: Default::default(),
            on: false,
            #[cfg(target_os = "macos")]
            full_spaces: None,
            #[cfg(target_os = "macos")]
            all_spaces: get("mini_all_spaces").is_none_or(|v| v == "1"),
            pinned: get("mini_pinned").map_or(PINNED_BY_DEFAULT, |v| v == "1"),
            lyrics: get("mini_lyrics").is_none_or(|v| v == "1"),
            lyrics_autohide: get("mini_lyrics_autohide").is_none_or(|v| v == "1"),
            swipe_to_corner: get("mini_swipe_to_corner").is_some_and(|v| v == "1"),
            cover_bg: get("mini_cover_bg").is_none_or(|v| v == "1"),
            pill_extended: get("mini_pill_extended").is_some_and(|v| v == "1"),
            cover_blur: get("mini_cover_blur")
                .and_then(|v| v.parse::<f32>().ok())
                .unwrap_or(6.0)
                .clamp(0.0, 10.0),
            cover_opacity: get("mini_cover_opacity")
                .and_then(|v| v.parse::<f32>().ok())
                .unwrap_or(55.0)
                .clamp(0.0, 100.0),
            pill_opacity: get("mini_pill_opacity")
                .and_then(|v| v.parse::<f32>().ok())
                .filter(|v| !v.is_nan())
                .unwrap_or(82.0)
                .clamp(10.0, 100.0),
            card_locked: get("mini_card_locked").is_some_and(|v| v == "1"),
            entered_at: f64::NEG_INFINITY,
            hovered_since_enter: false,
            card_leave_at: None,
            pill_hover_at: None,
            spring_w: PILL_REST,
            spring_h: PILL_HEIGHT,
            spring_r: PILL_HEIGHT * 0.5,
            vel_w: 0.0,
            vel_h: 0.0,
            vel_r: 0.0,
            spring_last: f64::NEG_INFINITY,
            pill_text_sig: 0,
            pill_measured_w: 0.0,
            pill_two_lines: false,
            anchor_x: 1.0,
            anchor_low: true,
            last_painted_shape: None,
            last_anchor_outer_px: None,
            cover_tex: None,
            pill_lyric_key: 0,
            pill_lyric_lines: None,
            pill_line_prev: String::new(),
            pill_line_cur: String::new(),
            pill_line_at: f64::NEG_INFINITY,
            pill_lyric_words: None,
            lyric_view: Default::default(),
            lyric_key: 0,
            lyric_lines: None,
            lyric_h: 0.0,
            volume_at: f64::NEG_INFINITY,
            chrome_at: f64::NEG_INFINITY,
            place: get(place_key())
                .and_then(|v| serde_json::from_str::<Place>(&v).ok())
                .map(|p| {
                    // A pill saved narrower (before it had the card's button) keeps its right
                    // edge, so one in the corner doesn't reopen partly off the screen.
                    let x = if pill_active() {
                        p.x + (p.w - PILL_WINDOW.x) * p.scale * p.zoom
                    } else {
                        p.x
                    };
                    clamp_size(Place { x, ..p })
                }),
            video_place: get(VIDEO_KEY).and_then(|v| serde_json::from_str::<Place>(&v).ok()),
            full: None,
            was_maximized: false,
            switch: None,
            wanted: None,
            shown_at: f64::NEG_INFINITY,
            cloaked: false,
            limits_scale: None,
            screens: SYSTEM,
            restored_max: None,
            shape: None,
            card: false,
            up: true,
            tall: false,
            lifted: false,
            grown: false,
            card_at: f64::NEG_INFINITY,
            video_shape: None,
            shaped: None,
            menu_button: None,
            picking: None,
            sized: None,
            asked_from: None,
            small: None,
            repaired: None,
        }
    }

    pub(super) fn cover_changed(&mut self) {
        self.cover_tex = None;
    }

    /// Picture in picture takes the video's shape: Windows keeps it while an edge is
    /// dragged, and any other resize gets it once it's over (keeping the side changed),
    /// as does a video of another shape coming on.
    fn keep_shape(&mut self, ctx: &egui::Context, now: f64, still: bool) {
        let ratio = self
            .video_shape
            .filter(|_| still && self.showing() && video_active() && self.switch.is_none());
        #[cfg(windows)]
        {
            let px = ctx.pixels_per_point();
            *SHAPE.lock().unwrap() = ratio.map(|r| (r, VIDEO_MIN * px, VIDEO_MAX * px));
        }
        let Some(ratio) = ratio else {
            if !self.showing() {
                self.video_shape = None;
            }
            (self.shaped, self.sized, self.asked_from) = (None, None, None);
            return;
        };
        let size = ctx.content_rect().size();
        if (size.x / ratio - size.y).abs() < 1.5 {
            (self.shaped, self.asked_from) = (Some(size), None);
            return;
        }
        let since = match self.sized {
            Some((s, since)) if (s - size).length() < 0.5 => since,
            _ => {
                self.sized = Some((size, now));
                now
            }
        };
        if self.asked_from.is_some_and(|a| (a - size).length() < 0.5) {
            return;
        }
        // Still being dragged: not yet. (The app may not see the button let go after a
        // resize the system did, so the pointer can't say.)
        if MOVING.load(std::sync::atomic::Ordering::Relaxed) {
            self.sized = Some((size, now));
            ctx.request_repaint_after(Duration::from_millis(50));
            return;
        }
        let wait = SNAP_AFTER - (now - since);
        if wait > 0.0 {
            ctx.request_repaint_after(Duration::from_secs_f64(wait.max(0.05)));
            return;
        }
        let by_height = self.shaped.is_some_and(|from| height_led(from, size));
        let target = in_shape(ratio, size, by_height, VIDEO_MIN, VIDEO_MAX);
        log::debug!("picture in picture: {size:?} to the video's shape, {target:?}");
        self.asked_from = Some(size);
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(target));
    }

    /// Clip the window to the pill (or its card) at `rect`.
    fn shape_to(&mut self, ctx: &egui::Context, rect: Rect, radius: f32) {
        // On the way back, the pill still draws until the window starts changing size.
        if self.switch.is_some() {
            return;
        }
        let shape = Some(region(
            rect.translate(-ctx.content_rect().min.to_vec2()),
            radius,
            ctx.pixels_per_point(),
        ));
        // Applied again if the window lost its region, and not counted as applied before the
        // window handle is known.
        if self.shape != shape || !crate::fullscreen::window_shaped() {
            self.shape = None;
            if crate::fullscreen::set_window_shape(shape) {
                self.shape = shape;
            }
        }
    }

    /// Grow the pill into its card, or back. Opening, the window grows down to the card's
    /// size (the pill stays at its top); the card opens upwards unless only below has room,
    /// for which [`Mini::lift`] moves the window up once it's grown.
    fn set_card(&mut self, ctx: &egui::Context, on: bool) {
        self.card = on;
        if on {
            self.card_at = ctx.input(|i| i.time);
        }
        if !on || self.tall {
            return;
        }
        self.up = self.opens_up(ctx);
        if let Some((outer_px, area_px)) = self.window_and_work_area_px(ctx) {
            let (ax, _) = compute_screen_anchor(
                outer_px,
                area_px,
                CARD_SIZE.y * ctx.pixels_per_point().max(0.5),
            );
            self.anchor_x = ax;
        } else {
            self.anchor_x = 1.0;
        }
        self.anchor_low = self.up;
        self.tall = true;
        self.limits(ctx, true);
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(CARD_WINDOW));
    }

    fn window_and_work_area_px(&self, ctx: &egui::Context) -> Option<(Rect, Rect)> {
        let area = (self.screens.work_area)()?;
        let outer_px = crate::fullscreen::window_rect().or_else(|| {
            let outer = ctx.input(|i| i.viewport().outer_rect)?;
            let ppp = ctx.pixels_per_point().max(0.5);
            Some(Rect::from_min_max(outer.min * ppp, outer.max * ppp))
        })?;
        Some((outer_px, area))
    }

    /// Whether the card should open upwards from the pill's current screen zone (bottom half
    /// opens up unless only below has room; top half opens down unless only above has room).
    fn opens_up(&self, ctx: &egui::Context) -> bool {
        let Some((outer_px, area)) = self.window_and_work_area_px(ctx) else {
            return self.up;
        };
        let ppp = ctx.pixels_per_point().max(0.5);
        let (_, up) = compute_screen_anchor(outer_px, area, CARD_SIZE.y * ppp);
        up
    }

    /// Detects the 6 monitor zones (`Left`/`Center`/`Right` × `Top`/`Bottom`) from the currently
    /// visible capsule or card bounds so collapsing and expanding always follow the screen quadrant.
    fn sync_screen_anchor(&mut self, ctx: &egui::Context, cur_w: f32, cur_h: f32) {
        let Some((outer_px, area)) = self.window_and_work_area_px(ctx) else {
            return;
        };
        if self
            .last_anchor_outer_px
            .is_some_and(|prev| (outer_px.min - prev).length() <= 2.0)
        {
            return;
        }
        let ppp = ctx.pixels_per_point().max(0.5);
        let win_w = CARD_WINDOW.x * ppp;
        let win_h = CARD_WINDOW.y * ppp;
        let (vis_x_px, vis_y_px, vis_w_px, vis_h_px) = if self.card {
            (
                outer_px.left(),
                outer_px.top(),
                outer_px.width(),
                outer_px.height(),
            )
        } else {
            let w_px = cur_w * ppp;
            let h_px = cur_h * ppp;
            let x_off = (1.0 + (CARD_WINDOW.x - 2.0 - cur_w) * self.anchor_x) * ppp;
            let y_off = if self.anchor_low {
                win_h - (1.0 + cur_h) * ppp
            } else {
                1.0 * ppp
            };
            (outer_px.left() + x_off, outer_px.top() + y_off, w_px, h_px)
        };
        let vis_px = Rect::from_min_size(pos2(vis_x_px, vis_y_px), vec2(vis_w_px, vis_h_px));
        let (new_x, new_low) = compute_screen_anchor(vis_px, area, CARD_SIZE.y * ppp);
        if (new_x - self.anchor_x).abs() <= 0.01 && new_low == self.anchor_low {
            self.last_anchor_outer_px = Some(outer_px.min);
            return;
        }
        if !self.card {
            let new_x_off = (1.0 + (CARD_WINDOW.x - 2.0 - cur_w) * new_x) * ppp;
            let new_y_off = if new_low {
                win_h - (1.0 + cur_h) * ppp
            } else {
                1.0 * ppp
            };
            let max_left = (area.right() - win_w).max(area.left());
            let max_top = (area.bottom() - win_h).max(area.top());
            let nx = (vis_x_px - new_x_off).clamp(area.left(), max_left);
            let ny = (vis_y_px - new_y_off).clamp(area.top(), max_top);
            crate::fullscreen::move_window(nx.round() as i32, ny.round() as i32);
            self.last_anchor_outer_px = Some(pos2(nx.round(), ny.round()));
        } else {
            self.last_anchor_outer_px = Some(outer_px.min);
        }
        self.anchor_x = new_x;
        self.anchor_low = new_low;
        self.lifted = new_low;
        self.up = new_low;
    }

    /// Move the window up for the card (the pill now at its bottom), or back down, keeping
    /// the pill where it is on screen.
    fn lift(&mut self, ctx: &egui::Context, up: bool) {
        let Some(outer) = ctx.input(|i| i.viewport().outer_rect) else {
            return;
        };
        self.lifted = up;
        let ppp = ctx.pixels_per_point();
        let travel = travel(ppp) * if up { -1.0 } else { 1.0 };
        crate::fullscreen::move_window(
            (outer.min.x * ppp).round() as i32,
            (outer.min.y * ppp + travel).round() as i32,
        );
    }

    /// Where the pill is, for its window at `p`: lower down while the card has lifted it.
    fn pill_place(&self, p: Place, ppp: f32) -> Place {
        let y = if self.lifted { p.y + travel(ppp) } else { p.y };
        clamp_size(Place { y, ..p })
    }

    pub fn save(&self, storage: &mut dyn eframe::Storage) {
        storage.set_string("mini_pinned", if self.pinned { "1" } else { "0" }.into());
        #[cfg(target_os = "macos")]
        storage.set_string(
            "mini_all_spaces",
            if self.all_spaces { "1" } else { "0" }.into(),
        );
        storage.set_string("mini_lyrics", if self.lyrics { "1" } else { "0" }.into());
        storage.set_string(
            "mini_lyrics_autohide",
            if self.lyrics_autohide { "1" } else { "0" }.into(),
        );
        storage.set_string(
            "mini_swipe_to_corner",
            if self.swipe_to_corner { "1" } else { "0" }.into(),
        );
        storage.set_string(
            "mini_cover_bg",
            if self.cover_bg { "1" } else { "0" }.into(),
        );
        storage.set_string(
            "mini_pill_extended",
            if self.pill_extended { "1" } else { "0" }.into(),
        );
        storage.set_string("mini_cover_blur", self.cover_blur.to_string());
        storage.set_string("mini_cover_opacity", self.cover_opacity.to_string());
        storage.set_string("mini_pill_opacity", self.pill_opacity.to_string());
        storage.set_string(
            "mini_card_locked",
            if self.card_locked { "1" } else { "0" }.into(),
        );
        let strip_key = if pill_active() {
            "mini_pill_window"
        } else {
            "mini_window"
        };
        for (key, place) in [(strip_key, &self.place), (VIDEO_KEY, &self.video_place)] {
            if let Some(p) = place {
                storage.set_string(key, serde_json::to_string(p).unwrap_or_default());
            }
        }
    }

    /// Ask for the strip (true) or the full window; started by [`Mini::take_request`].
    pub fn request(&mut self, on: bool) {
        self.wanted = Some(on);
    }

    /// The switch to start now, if any (not while one runs).
    pub fn take_request(&mut self) -> Option<bool> {
        if self.switch.is_some() {
            return None;
        }
        self.wanted.take()
    }

    /// Where it's headed once queued switches are done: what Ctrl+M flips.
    pub fn target(&self) -> bool {
        self.wanted.unwrap_or_else(|| self.active())
    }

    /// The strip is showing or on its way.
    pub fn active(&self) -> bool {
        self.switch.as_ref().map_or(self.on, |s| s.to_mini)
    }

    /// The strip is showing, or the window is switching either way: the full window's
    /// pages and now playing aren't up.
    pub fn busy(&self) -> bool {
        self.on || self.switch.is_some()
    }

    /// The strip is showing (not mid-switch).
    pub fn showing(&self) -> bool {
        self.on && self.switch.is_none()
    }

    /// The pill is up, on the way back included (it's drawn until the window starts
    /// changing size): the window around it is see-through.
    pub fn pill_showing(&self) -> bool {
        pill_now() && self.on
    }

    /// This mini player's last place.
    fn place(&self) -> Option<Place> {
        if video_active() {
            self.video_place
        } else {
            self.place
        }
    }

    fn set_place(&mut self, p: Place) {
        if video_active() {
            self.video_place = Some(clamp_size(p));
        } else {
            self.place = Some(p);
        }
    }

    /// The old layout stays until the window starts changing size.
    pub fn layout(&self, ctx: &egui::Context) -> Layout {
        match &self.switch {
            Some(sw) if (ctx.content_rect().size() - sw.from).length() > 1.0 => Layout::Blank,
            _ if self.on => Layout::Mini,
            _ => Layout::Full,
        }
    }

    /// The full window's place in eframe's format, while eframe's own would be wrong: with
    /// the strip up or on its way back (eframe's is the strip's), and while the full window
    /// is still maximized after it (eframe took the strip's as its normal size).
    pub fn full_window(&self) -> Option<String> {
        if self.active() || self.switch.is_some() {
            return self.full.map(|(p, max)| p.eframe_window(max));
        }
        self.restored_max
            .map(|p| p.eframe_window(true))
            .or_else(|| self.repaired.map(|(p, max)| p.eframe_window(max)))
    }

    /// The new layout fades in from `base` (the background's own colour): drawn over
    /// everything, since pages and popups paint on layers of their own.
    pub fn fade_in(&self, ctx: &egui::Context, now: f64, base: Color32) {
        if theme::anim_off() {
            return;
        }
        let t = ((now - self.shown_at) / theme::secs(0.18)).clamp(0.0, 1.0) as f32;
        if t >= 1.0 {
            return;
        }
        ctx.request_repaint();
        let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("mini-fade"));
        ctx.layer_painter(layer).rect_filled(
            ctx.content_rect(),
            0.0,
            base.gamma_multiply(1.0 - theme::ease_out(t)),
        );
    }

    #[cfg(target_os = "macos")]
    pub(super) fn sync_click_activation(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        use objc2::runtime::NSObjectProtocol;
        use objc2::{msg_send, sel};
        use objc2_app_kit::NSView;
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};

        if self.showing() == self.full_prevents_activation.is_some() {
            return;
        }
        let Ok(handle) = frame.window_handle() else {
            return;
        };
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
            return;
        };
        // SAFETY: eframe lends its root view on the UI thread.
        let view = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
        let Some(window) = view.window() else { return };

        // The root NSWindow already exists. AppKit applies the nonactivating NSPanel
        // style at creation, so preserve and restore the window's click behavior directly.
        if window.respondsToSelector(sel!(_preventsActivation))
            && window.respondsToSelector(sel!(_setPreventsActivation:))
        {
            // SAFETY: checked the BOOL getter and setter on this main-thread window.
            unsafe {
                let value = self.full_prevents_activation.take().unwrap_or_else(|| {
                    let original: bool = msg_send![&*window, _preventsActivation];
                    self.full_prevents_activation = Some(original);
                    true
                });
                let _: () = msg_send![&*window, _setPreventsActivation: value];
            }
            // A click on the mini player didn't make this the active app, so the full
            // window would come back behind the one in front.
            if !self.showing() {
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
        }
    }

    /// Switch to the strip or back. The full window leaves full screen first (the caller's).
    /// `video`: going to the mini player with a video on show, which it then plays.
    pub fn toggle(&mut self, ctx: &egui::Context, now: f64, video: bool) {
        if self.switch.is_some() {
            return;
        }
        let to_mini = !self.on;
        if to_mini {
            VIDEO.store(video, std::sync::atomic::Ordering::Relaxed);
        }
        // The switch keeps the full window's place from here.
        self.repaired = None;
        // The window's title follows (`App::sync_title`).
        let mut step = Step::Resize;
        self.card = false;
        if to_mini {
            self.was_maximized = ctx.input(|i| i.viewport().maximized == Some(true));
            if self.was_maximized {
                ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
                step = Step::Unmaximize;
            }
        }
        self.switch = Some(Switch {
            to_mini,
            step,
            since: now,
            from: ctx.content_rect().size(),
        });
        ctx.request_repaint();
    }

    pub fn set_pinned(&mut self, ctx: &egui::Context, on: bool) {
        self.pinned = on;
        if self.active() {
            set_level(ctx, on);
        }
    }

    #[cfg(target_os = "macos")]
    pub(super) fn sync_spaces(&mut self, frame: &eframe::Frame) {
        use objc2_app_kit::{NSView, NSWindowCollectionBehavior as Behavior};
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};

        // Only a mini player kept on top follows every Space; unpinned, it stays on its own.
        let all_spaces = self.showing() && self.pinned && self.all_spaces;
        if all_spaces == self.full_spaces.is_some() {
            return;
        }
        let Ok(handle) = frame.window_handle() else {
            return;
        };
        let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
            return;
        };
        // SAFETY: the frame lends the main window's view on its UI thread.
        let view = unsafe { appkit.ns_view.cast::<NSView>().as_ref() };
        let Some(window) = view.window() else { return };

        let current = window.collectionBehavior();
        let assignment = Behavior::CanJoinAllSpaces | Behavior::MoveToActiveSpace;
        let spaces = if let Some(saved) = self.full_spaces.take() {
            saved
        } else {
            self.full_spaces = Some(current & assignment);
            Behavior::CanJoinAllSpaces
        };
        let next = (current - assignment) | spaces;
        if next != current {
            window.setCollectionBehavior(next);
        }
    }

    /// Once a frame: drive a switch, note the strip's place, keep the size limits right.
    /// `fullscreen`: the app's own full screen, which winit doesn't know of.
    pub fn tick(&mut self, ctx: &egui::Context, now: f64, fullscreen: bool) {
        let scale = ctx.input(|i| i.viewport().native_pixels_per_point);
        // winit keeps the limits in pixels: again after a move to another scale or a zoom.
        if self
            .limits_scale
            .is_some_and(|s| s != ctx.pixels_per_point())
            && self.switch.is_none()
        {
            self.limits(ctx, self.on);
            // Nor through a zoom: the strip is asked for its own size again.
            if self.on
                && !video_active()
                && !pill_active()
                && !self.tall
                && let Some(p) = self.place
            {
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(clamp_size(p).size()));
            }
        }
        if self.restored_max.is_some()
            && self.switch.is_none()
            && ctx.input(|i| i.viewport().maximized == Some(false))
        {
            self.restored_max = None;
        }
        let (minimized, maximized) = ctx.input(|i| {
            (
                i.viewport().minimized == Some(true),
                i.viewport().maximized == Some(true),
            )
        });
        // Win+Up or a drag onto the screen's top edge: the strip has one height.
        if self.showing() && maximized && !minimized {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
        }
        // Minimized, the platform says no place (and the strip's isn't one maximized).
        if self.showing()
            && !minimized
            && !maximized
            && let Some(p) = Place::current(ctx).filter(|p| p.w >= width_limits().0 - 1.0)
        {
            let p = self.pill_place(p, ctx.pixels_per_point());
            self.set_place(p);
        }
        // Full screen fills the monitor whatever the zoom: no minimum then.
        let fullscreen = fullscreen || ctx.input(|i| i.viewport().fullscreen == Some(true));
        if !self.on && self.switch.is_none() && !minimized && !fullscreen {
            self.keep_full_place(ctx, maximized);
            if !maximized {
                self.grow_full(ctx, now);
            }
        }
        self.keep_shape(ctx, now, !minimized && !maximized);
        // Whichever way a switch ended, or if none is left, the window is shown again.
        if self.cloaked && self.switch.is_none() {
            self.cloaked = false;
            crate::fullscreen::set_cloaked(false);
        }
        let Some(sw) = &mut self.switch else { return };
        ctx.request_repaint_after(Duration::from_millis(16));
        let waited = now - sw.since;
        let to_mini = sw.to_mini;
        let next = match sw.step {
            Step::Unmaximize => {
                let down = ctx.input(|i| i.viewport().maximized != Some(true));
                // Its normal place, at once: closing before the next step still saves it.
                if down {
                    self.full = Place::current(ctx).map(|p| (self.full_place(p, frame(ctx)), true));
                }
                (down || waited > 0.5).then_some(Step::Resize)
            }
            Step::Resize => Some(self.resize(ctx, to_mini)),
            Step::Rescale(target) => (scale.is_some_and(|s| (s - target.scale).abs() < 0.01)
                || waited > 0.6)
                .then(|| {
                    self.limits(ctx, to_mini);
                    let size = go_size(target, ctx.zoom_factor(), to_mini);
                    ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
                    Step::Settle(Some(size))
                }),
            Step::Settle(size) => {
                let done = match size {
                    Some(size) => (ctx.content_rect().size() - size).length() < 2.0,
                    None => ctx.input(|i| i.viewport().maximized == Some(true)),
                };
                if done || waited > 0.4 {
                    log::info!(
                        "{}: {:?}{}",
                        if to_mini {
                            "mini player"
                        } else {
                            "full window"
                        },
                        Place::current(ctx),
                        if done { "" } else { " (timed out)" }
                    );
                    self.on = to_mini;
                    if !to_mini {
                        self.restored_max =
                            self.full.take().filter(|(_, max)| *max).map(|(p, _)| p);
                    }
                    self.switch = None;
                    self.shown_at = now;
                    if to_mini && pill_now() {
                        self.entered_at = now;
                        self.hovered_since_enter = false;
                        self.card_leave_at = None;
                        self.pill_hover_at = None;
                        self.spring_w = PILL_OPEN;
                        self.spring_h = CARD_SIZE.y;
                        self.spring_r = CARD_RADIUS;
                        self.vel_w = 0.0;
                        self.vel_h = 0.0;
                        self.vel_r = 0.0;
                        self.spring_last = now;
                        self.pill_text_sig = 0;
                        self.last_painted_shape = None;
                        self.last_anchor_outer_px = None;
                        self.set_card(ctx, true);
                    }
                    // Shown again with the fade-in's first frame.
                    if self.cloaked {
                        self.cloaked = false;
                        crate::fullscreen::set_cloaked(false);
                    }
                    return;
                }
                None
            }
        };
        if let (Some(step), Some(sw)) = (next, &mut self.switch) {
            sw.step = step;
            sw.since = now;
        }
    }

    /// Whether a place is (at least partly) on a connected monitor. Test runs live off-screen.
    fn visible(&self, p: Place, frame: Vec2) -> bool {
        // Its top middle, where it can be grabbed: a sliver on screen isn't enough.
        let r = p.rect_px(frame);
        let grip = Rect::from_center_size(
            pos2(r.center().x, r.top() + 12.0 * p.scale),
            vec2(r.width().min(120.0 * p.scale), 16.0 * p.scale),
        );
        std::env::var_os("YTM_BACKGROUND").is_some() || (self.screens.on_a_monitor)(grip)
    }

    /// The full window's place to go back to. One below its minimum size (the strip's
    /// own, when a window maximized from the strip is restored down) is never kept: the
    /// default size, fitted to the monitor and centered on it, instead.
    fn full_place(&self, p: Place, frame: Vec2) -> Place {
        if !too_small(p.size()) {
            return p;
        }
        let min = Vec2::from(crate::MIN_SIZE);
        // Test runs stay off-screen, where they are.
        match (self.screens.work_area)().filter(|_| std::env::var_os("YTM_BACKGROUND").is_none()) {
            Some(area) => {
                let room = area.size() / (p.scale * p.zoom) - frame;
                let size = Vec2::from(crate::DEFAULT_SIZE).min(room * 0.9).max(min);
                centered(area, size, frame, p.scale, p.zoom)
            }
            None => Place {
                w: p.w.max(min.x),
                h: p.h.max(min.y),
                ..p
            },
        }
    }

    /// Once the full window has been below its minimum size, the place to save for it: a
    /// fitted one while it's that small, then wherever it goes.
    fn keep_full_place(&mut self, ctx: &egui::Context, maximized: bool) {
        if maximized {
            if let Some((_, max)) = &mut self.repaired {
                *max = true;
            }
            return;
        }
        if self.repaired.is_none() && !too_small(ctx.content_rect().size()) {
            return;
        }
        self.repaired = Place::current(ctx).map(|p| (self.full_place(p, frame(ctx)), false));
    }

    /// A full window below its minimum size grows to it, kept on its monitor. Windows
    /// doesn't hold a window restored down from maximized to its minimum, so one whose
    /// normal size is the strip's shows the full layout squeezed into it. It waits for the
    /// size to hold a moment: at launch, a saved one too small is already being reset.
    fn grow_full(&mut self, ctx: &egui::Context, now: f64) {
        let size = ctx.content_rect().size();
        if !too_small(size) {
            self.small = None;
            return;
        }
        // Not while Windows moves it (a drag right after restoring down): once let go.
        if moving() {
            ctx.request_repaint_after(Duration::from_millis(50));
            return;
        }
        match self.small {
            Some((s, _, true)) if s == size => return,
            Some((s, since, false)) if s == size && now - since >= 0.2 => {}
            held => {
                if held.is_none_or(|(s, ..)| s != size) {
                    self.small = Some((size, now, false));
                }
                ctx.request_repaint_after(Duration::from_millis(50));
                return;
            }
        }
        self.small = Some((size, now, true));
        let target = size.max(Vec2::from(crate::MIN_SIZE));
        log::info!("full window {size:?} is below the minimum size; growing to {target:?}");
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(target));
        // Test runs stay off-screen, where they are.
        if std::env::var_os("YTM_BACKGROUND").is_some() {
            return;
        }
        if let (Some(here), Some(area)) = (Place::current(ctx), (self.screens.work_area)()) {
            let outer = (target + frame(ctx)) * here.scale * here.zoom;
            let at = pos2(here.x, here.y);
            let to = at.min(area.max - outer).max(area.min);
            if to != at {
                ctx.send_viewport_cmd(ViewportCommand::OuterPosition(to / ctx.pixels_per_point()));
            }
        }
    }

    /// Move and size the window for the new mode; the step to wait in after.
    fn resize(&mut self, ctx: &egui::Context, to_mini: bool) -> Step {
        let now_place = Place::current(ctx);
        let full_frame = frame(ctx);
        let hide_frame = cfg!(target_os = "macos") || pill_now();
        let frame = if to_mini && hide_frame {
            Vec2::ZERO
        } else {
            full_frame
        };
        #[cfg(target_os = "macos")]
        if !pill_now() {
            titlebar::set_mini(to_mini);
        }
        if pill_now() {
            ctx.send_viewport_cmd(ViewportCommand::Decorations(
                !to_mini && !titlebar::custom(),
            ));
            // Hidden first: the frame comes back at once, the size a frame or two later.
            if !to_mini {
                self.cloaked = true;
                crate::fullscreen::set_cloaked(true);
            }
            self.shape = None;
            crate::fullscreen::set_window_shape(None);
        }
        if to_mini {
            self.full = now_place.map(|p| (self.full_place(p, full_frame), self.was_maximized));
            let target = match (self.place(), now_place) {
                // Test runs stay off-screen, where they are; YTM_MINI_W tries other widths.
                (_, Some(here)) if std::env::var_os("YTM_BACKGROUND").is_some() => {
                    let w = std::env::var("YTM_MINI_W")
                        .ok()
                        .and_then(|w| w.parse().ok())
                        .unwrap_or(mini_size().x);
                    clamp_size(Place {
                        w,
                        h: mini_size().y,
                        ..here
                    })
                }
                (Some(p), _) if self.visible(p, frame) => p,
                (_, here) => {
                    let scale = here.map_or(1.0, |h| h.scale);
                    // Not Windows: the bottom right of the full window, where the player bar was.
                    let area = (self.screens.work_area)()
                        .or_else(|| here.map(|h| h.rect_px(frame)))
                        .unwrap_or(Rect::from_min_size(Pos2::ZERO, SIZE * scale));
                    corner_place(area, frame, scale, ctx.zoom_factor())
                }
            };
            set_level(ctx, self.pinned);
            self.go(ctx, target, false, true)
        } else {
            if let Some(p) = now_place {
                let p = self.pill_place(p, ctx.pixels_per_point());
                self.set_place(p);
            }
            (self.tall, self.lifted, self.grown) = (false, false, false);
            self.last_painted_shape = None;
            self.last_anchor_outer_px = None;
            set_level(ctx, false);
            // Kept until the window has settled: a save meanwhile still writes it.
            match self.full {
                Some((p, max)) if self.visible(p, frame) => self.go(ctx, p, max, false),
                // Its monitor is gone: its size, in the middle of the strip's monitor.
                full => {
                    let zoom = ctx.zoom_factor();
                    let size =
                        full.map_or(Vec2::from(crate::DEFAULT_SIZE), |(p, _)| p.size_at(zoom));
                    let max = full.is_some_and(|(_, max)| max);
                    match ((self.screens.work_area)(), now_place) {
                        (Some(area), Some(here)) => {
                            // Its new place is the one to save (and restore down to).
                            let target = centered(area, size, frame, here.scale, zoom);
                            self.full = Some((target, max));
                            self.go(ctx, target, max, false)
                        }
                        _ => {
                            self.limits(ctx, false);
                            ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
                            Step::Settle(Some(size))
                        }
                    }
                }
            }
        }
    }

    /// Move first, then the limits (changing them can resize the window at once, which
    /// could carry it onto another monitor before the move), then the size.
    fn go(&mut self, ctx: &egui::Context, target: Place, maximize: bool, mini: bool) -> Step {
        let ppp = ctx.pixels_per_point();
        ctx.send_viewport_cmd(ViewportCommand::OuterPosition(
            pos2(target.x, target.y) / ppp,
        ));
        self.limits(ctx, mini);
        let scale = ctx.input(|i| i.viewport().native_pixels_per_point);
        if scale.is_some_and(|s| (s - target.scale).abs() >= 0.01) && !maximize {
            // Points mean another size there: wait for the move to land.
            return Step::Rescale(target);
        }
        let size = go_size(target, ctx.zoom_factor(), mini);
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
        if maximize {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(true));
            return Step::Settle(None);
        }
        Step::Settle(Some(size))
    }

    /// The window's size limits for a mode. Shrinking sets them first, so the full
    /// window's minimum doesn't hold the strip up.
    fn limits(&mut self, ctx: &egui::Context, mini: bool) {
        if mini && video_active() {
            ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(VIDEO_MIN));
            ctx.send_viewport_cmd(ViewportCommand::MaxInnerSize(VIDEO_MAX));
        } else if mini {
            let ((min, max), h) = (
                width_limits(),
                if self.tall {
                    CARD_WINDOW.y
                } else {
                    mini_size().y
                },
            );
            ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(vec2(min, h)));
            ctx.send_viewport_cmd(ViewportCommand::MaxInnerSize(vec2(max, h)));
        } else {
            ctx.send_viewport_cmd(ViewportCommand::MaxInnerSize(Vec2::INFINITY));
            ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(Vec2::from(crate::MIN_SIZE)));
        }
        self.limits_scale = Some(ctx.pixels_per_point());
    }
}

/// The strip: cover, title and artists, rating and playback controls, a seek
/// line along the bottom, and pin / full window / close at the top right.
pub fn strip(app: &mut App, ui: &mut Ui, now: f64) {
    let ctx = ui.ctx().clone();
    let r = ctx.content_rect();
    // Its background moves the window; a double-click goes back to the full window.
    if titlebar::drag_strip(ui, r, "mini").double_clicked() {
        app.actions.push(Action::Mini(false));
    }
    ui.painter().rect_filled(r, 0.0, theme::panel(0.18));

    let track = app.current().cloned();
    let pad = 12.0;
    let art = Rect::from_min_size(
        r.min + Vec2::splat(pad),
        Vec2::splat(r.height() - 2.0 * pad - 4.0),
    );
    match &track {
        Some(t) => paint_cover(ui, art, &t.thumbs, theme::thumb_radius() + 1.0, 1.0),
        None => {
            ui.painter()
                .rect_filled(art, theme::thumb_radius() + 1.0, theme::glass_panel(0.08));
            icon_at(ui, art.center(), icon::MUSIC, 28.0, theme::text_faint());
        }
    }
    // The wheel over the cover sets the volume.
    app.volume_wheel.cover(ui, art, false);

    // Leave the title the full row until the window controls appear.
    let scope = ui.scope_id();
    // By a key, not the label: the pin's changes, and its focus has to stay.
    let btn_id = move |key: &str| scope.with(("mini-btn", key));
    let focused = ctx
        .memory(|m| m.focused())
        .is_some_and(|f| ["close", "full", "pin"].iter().any(|k| btn_id(k) == f));
    let over = ctx
        .input(|i| i.pointer.hover_pos())
        .is_some_and(|p| r.contains(p));
    let reveal = theme::anim_bool(&ctx, "mini-btns", over || focused, 0.15);
    let count = if own_close_button() { 3.0 } else { 2.0 };

    // Title and artists.
    let x0 = art.right() + 12.0;
    let x1 = r.right() - 10.0;
    let text_w = (x1 - x0).max(20.0);
    let title_w = if cfg!(target_os = "macos") && reveal > 0.0 {
        text_w - 30.0 * count
    } else {
        text_w
    };
    let (title, artists) = match &track {
        Some(t) => (
            t.title.clone(),
            t.artists
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>()
                .join(", "),
        ),
        None => (
            crate::tr!("player-nothing-playing").to_owned(),
            String::new(),
        ),
    };
    let explicit = track.as_ref().is_some_and(|t| t.explicit);
    let tr = super::widgets::title_at(
        ui,
        pos2(x0, art.top() + 1.0),
        &title,
        explicit,
        theme::semibold(14.5),
        theme::text(),
        title_w,
    );
    if let Some(t) = &track {
        named(
            ui.interact(tr, ui.scope_id().with("mini-title"), Sense::hover()),
            &super::widgets::song_name(&t.title, t.explicit),
        )
        .on_hover_text(&t.title);
    }
    text_at(
        ui,
        pos2(x0, art.top() + 22.0),
        &artists,
        theme::regular(12.5),
        theme::text_dim(),
        text_w,
    );

    if !cfg!(target_os = "macos") {
        let backdrop = Rect::from_min_max(
            pos2(r.right() - 6.0 - 30.0 * count - 2.0, r.top() + 2.0),
            pos2(r.right() - 2.0, r.top() + 38.0),
        );
        // Opaque, so the title under it fades out instead of showing through.
        let pill = theme::lerp_color(
            super::shell::base_color(app),
            if theme::light() {
                Color32::WHITE
            } else {
                Color32::BLACK
            },
            0.55,
        );
        ui.painter()
            .rect_filled(backdrop, 9.0, pill.gamma_multiply(reveal));
    }
    let mut bx = r.right() - 6.0;
    let mut top_btn =
        |ui: &mut Ui, glyph: char, key: &str, name: &str, close: bool, on: bool| -> bool {
            let b = Rect::from_min_size(pos2(bx - 28.0, r.top() + 6.0), Vec2::splat(28.0));
            bx -= 30.0;
            let resp = ui.interact(b, btn_id(key), Sense::click());
            let resp = named(resp, name)
                .on_hover_text(name)
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            let down = resp.is_pointer_button_down_on();
            let fg = if cfg!(target_os = "macos") {
                let h = theme::anim_bool(
                    ui.ctx(),
                    resp.id.with("h"),
                    resp.hovered() || resp.has_focus(),
                    0.12,
                );
                theme::text().gamma_multiply(0.84 + 0.16 * h)
            } else {
                let h = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.12);
                if h > 0.0 {
                    let fill = if close {
                        Color32::from_rgb(0xC4, 0x2B, 0x1C).gamma_multiply(h)
                    } else {
                        theme::glass(if down { 0.16 } else { 0.10 } * h)
                    };
                    ui.painter()
                        .rect_filled(b, 6.0, fill.gamma_multiply(reveal));
                }
                let idle = if on { theme::text() } else { theme::text_dim() };
                theme::lerp_color(idle, if close { Color32::WHITE } else { theme::text() }, h)
            };
            icon_at(
                ui,
                b.center(),
                glyph,
                if down { 13.0 } else { 14.0 },
                fg.gamma_multiply(reveal),
            );
            if resp.has_focus() {
                ui.painter().rect_stroke(
                    b.shrink(1.0),
                    6.0,
                    egui::Stroke::new(1.5, theme::text()),
                    egui::StrokeKind::Inside,
                );
            }
            // Not while still hidden: a quick click there was meant for the strip.
            resp.clicked() && (reveal > 0.5 || resp.has_focus())
        };
    // The system's frame has its own close button.
    if own_close_button() && top_btn(ui, icon::X, "close", crate::tr!("ui-close"), true, false) {
        close_window(app, &ctx);
    }
    if top_btn(
        ui,
        icon::MAXIMIZE_2,
        "full",
        &crate::tr!(
            "player-with-shortcut",
            action = crate::tr!("player-full-window"),
            key = "Ctrl+M"
        ),
        false,
        false,
    ) {
        app.actions.push(Action::Mini(false));
    }
    let pinned = app.mini.pinned;
    if top_btn(
        ui,
        if pinned { icon::PIN } else { icon::PIN_OFF },
        "pin",
        if pinned {
            crate::tr!("ui-unpin-window")
        } else {
            crate::tr!("settings-keep-on-top")
        },
        false,
        pinned,
    ) {
        app.mini.set_pinned(&ctx, !pinned);
    }

    // One group, centred under the text: like, dislike, previous, play, next, volume.
    let cy = art.bottom() - 17.0;
    let show_dislike = app.rating_settings.player_button;
    let gap = if show_dislike { 36.0 } else { 44.0 };
    let cx = (x0 + x1) / 2.0 + if show_dislike { gap / 2.0 } else { 0.0 };
    let enabled = track.is_some();
    let small = |ui: &mut Ui, c: Pos2, glyph: char, name: &str| -> bool {
        let b = Rect::from_center_size(c, Vec2::splat(34.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(b));
        widgets::icon_button(&mut child, glyph, 18.0, name, false).clicked()
    };
    if small(
        ui,
        pos2(cx - gap, cy),
        icon::SKIP_BACK,
        crate::tr!("ui-previous"),
    ) && enabled
    {
        app.prev();
    }
    if small(
        ui,
        pos2(cx + gap, cy),
        icon::SKIP_FORWARD,
        crate::tr!("ui-next"),
    ) && enabled
    {
        app.next();
    }
    let playing = app.playing();
    let pr = Rect::from_center_size(pos2(cx, cy), Vec2::splat(36.0));
    let presp = named(
        ui.interact(pr, ui.scope_id().with("mini-play"), Sense::click()),
        if playing {
            crate::tr!("ui-pause")
        } else {
            crate::tr!("ui-play")
        },
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand);
    let ph = theme::anim_bool(&ctx, presp.id.with("h"), presp.hovered(), 0.15);
    let scale = if presp.is_pointer_button_down_on() {
        0.92
    } else {
        1.0 + 0.05 * ph
    };
    let c = pr.center();
    ui.painter().circle_filled(
        c,
        18.0 * scale,
        if theme::light() {
            theme::text()
        } else {
            Color32::WHITE
        },
    );
    play_glyph(app, ui, c, 1.0, theme::on_text(), now);
    if presp.clicked() && enabled {
        app.toggle();
    }

    if let Some(t) = &track {
        // What's heard, like Now playing's menu: a song version standing in for the music video.
        let t = &app.playing_track().cloned().unwrap_or_else(|| t.clone());
        let liked = app.heard_liked();
        let lpos = pos2(cx - gap * if show_dislike { 3.0 } else { 2.0 }, cy);
        let lresp = ui.interact(
            Rect::from_center_size(lpos, Vec2::splat(32.0)),
            ui.scope_id().with(("mini-like", &t.id, app.generation)),
            Sense::click(),
        );
        let name = if liked {
            crate::tr!("ui-unlike")
        } else {
            crate::tr!("ui-like")
        };
        let lresp = named(lresp, name).on_hover_cursor(egui::CursorIcon::PointingHand);
        let gesture = super::ratings::like_gesture(ui, &lresp, (), liked, None);
        let lh = theme::anim_bool(&ctx, lresp.id.with("h"), lresp.hovered(), 0.15);
        let pop = theme::anim_bool(&ctx, ("liked", &t.id), liked, 0.3);
        ui.painter()
            .circle_filled(lpos, 16.0, theme::glass(0.1 * lh));
        let size = RATING_ICON_SIZE * (1.0 + 0.25 * (pop * std::f32::consts::PI).sin());
        let outline = theme::lerp_color(
            theme::lerp_color(theme::text_dim(), theme::text(), lh),
            theme::RED,
            pop,
        );
        super::ratings::unlike_heart(ui, lpos, size, pop, outline, theme::RED, gesture.progress);
        if gesture.hint {
            super::ratings::unlike_hint(ui, &lresp);
        }
        if gesture.activate
            && let Some(action) = app.heard_like_action(!liked)
        {
            app.actions.push(action);
        }
        if show_dislike {
            let rect = Rect::from_center_size(pos2(cx - 2.0 * gap, cy), Vec2::splat(34.0));
            super::ratings::player_button(app, ui, rect, t, RATING_ICON_SIZE, true);
        }
    }

    // Volume: click to mute, scroll to change.
    let vol = app.audio.volume();
    let vpos = pos2(cx + 2.0 * gap, cy);
    let vresp = ui.interact(
        Rect::from_center_size(vpos, Vec2::splat(32.0)),
        ui.scope_id().with("mini-vol"),
        Sense::click(),
    );
    let pct = crate::tr!("player-volume-level", percent = (vol * 100.0).round());
    let vresp = named(vresp, crate::tr!("ui-mute"))
        .on_hover_text(pct)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let vh = theme::anim_bool(&ctx, vresp.id.with("h"), vresp.hovered(), 0.15);
    ui.painter()
        .circle_filled(vpos, 16.0, theme::glass(0.1 * vh));
    let vglyph = if vol == 0.0 {
        icon::VOLUME_X
    } else if vol < 0.5 {
        icon::VOLUME_1
    } else {
        icon::VOLUME_2
    };
    icon_at(
        ui,
        vpos,
        vglyph,
        17.0,
        theme::lerp_color(theme::text_dim(), theme::text(), vh),
    );
    if vresp.hovered() {
        let scroll = super::autoscroll::wheel_y(ui);
        if scroll != 0.0 {
            app.audio
                .set_volume((vol + scroll * app.volume_per_px()).clamp(0.0, 1.0));
        }
    }
    if vresp.clicked() {
        toggle_mute(app, ui);
    }

    seek_line(app, ui, r, track.as_ref());
}

/// What's on the play button, `k` times the strip's size: play, pause or a spinner.
fn play_glyph(app: &App, ui: &Ui, c: Pos2, k: f32, glyph: Color32, now: f64) {
    let morph = theme::anim_bool(
        ui.ctx(),
        "mini-play-morph",
        app.playing() || app.buffering,
        0.18,
    );
    if app.buffering {
        let a = now as f32 * 6.0;
        let pts = (0..20)
            .map(|i| c + vec2((a + i as f32 * 0.22).cos(), (a + i as f32 * 0.22).sin()) * 7.0 * k)
            .collect();
        ui.painter()
            .add(egui::Shape::Path(egui::epaint::PathShape::line(
                pts,
                egui::epaint::PathStroke::new(2.0, glyph),
            )));
        ui.ctx().request_repaint_after(Duration::from_millis(33));
    } else if morph > 0.5 {
        widgets::pause_bars(ui, c, 6.5 * k * (2.0 * morph - 1.0).max(0.4), glyph);
    } else {
        widgets::play_triangle(ui, c, 7.0 * k * (1.0 - 2.0 * morph).max(0.4), glyph);
    }
}

fn should_auto_collapse(
    locked: bool,
    busy: bool,
    hovered: bool,
    hovered_since_enter: bool,
    since_enter: f64,
    left_for: f64,
) -> bool {
    if locked || busy || hovered {
        return false;
    }
    if hovered_since_enter {
        left_for >= CARD_LEAVE_DELAY
    } else {
        since_enter >= CARD_ENTER_GRACE
    }
}

fn should_auto_expand(hovered: bool, hovered_for: f64, clicked: bool) -> bool {
    clicked || (hovered && hovered_for >= PILL_HOVER_EXPAND_DELAY)
}

/// Collapses embedded line breaks and runs of whitespace so pill text always stays on 1 line.
fn normalize_single_line_lyric(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn compute_pill_width(text_w: f32, show_eq: bool) -> f32 {
    let left_chrome = 40.0;
    let right_chrome = if show_eq { 32.0 } else { 16.0 };
    let inner_pad = 12.0;
    (text_w + left_chrome + right_chrome + inner_pad).clamp(PILL_MIN_W, PILL_OPEN)
}

/// Lays out `text` strictly on a single line inside `max_w`, slightly stepping down the font size
/// before truncating with `…` so lyrics never wrap onto a second line inside the 38 px pill.
fn fit_single_line_galley(
    ui: &Ui,
    text: &str,
    base_sz: f32,
    color: Color32,
    max_w: f32,
) -> std::sync::Arc<egui::Galley> {
    let candidates = [
        base_sz,
        (base_sz - 1.0).max(11.2),
        (base_sz - 1.7).max(10.5),
    ];
    for &sz in &candidates {
        let g = ui
            .painter()
            .layout_no_wrap(text.to_owned(), theme::semibold(sz), color);
        if g.size().x <= max_w {
            return g;
        }
    }
    widgets::galley(ui, text, theme::semibold(10.5), color, max_w)
}

fn step_spring(
    pos: &mut f32,
    vel: &mut f32,
    target: f32,
    stiffness: f32,
    damping: f32,
    dt: f32,
) -> bool {
    let dt = dt.clamp(0.0, 0.05);
    if dt <= 0.0 {
        return (*pos - target).abs() > 0.15 || vel.abs() > 2.0;
    }
    let sub_dt = dt * 0.5;
    for _ in 0..2 {
        let force = (target - *pos) * stiffness - *vel * damping;
        *vel += force * sub_dt;
        *pos += *vel * sub_dt;
    }
    if (*pos - target).abs() < 0.15 && vel.abs() < 2.0 {
        *pos = target;
        *vel = 0.0;
        false
    } else {
        true
    }
}

fn snap_rect(rect: Rect, ppp: f32) -> Rect {
    let ppp = ppp.max(0.5);
    let snap = |v: f32| (v * ppp).round() / ppp;
    Rect::from_min_max(
        pos2(snap(rect.left()), snap(rect.top())),
        pos2(snap(rect.right()), snap(rect.bottom())),
    )
}

fn compute_screen_anchor(visual_rect_px: Rect, area_px: Rect, card_h_px: f32) -> (f32, bool) {
    let center = visual_rect_px.center();
    let rx = ((center.x - area_px.left()) / area_px.width().max(1.0)).clamp(0.0, 1.0);
    let anchor_x = if rx < 0.35 {
        0.0
    } else if rx > 0.65 {
        1.0
    } else {
        0.5
    };
    let ry = ((center.y - area_px.top()) / area_px.height().max(1.0)).clamp(0.0, 1.0);
    let travel_px = (card_h_px - visual_rect_px.height()).max(0.0);
    let fits_up = visual_rect_px.top() - travel_px >= area_px.top();
    let fits_down = visual_rect_px.top() + card_h_px <= area_px.bottom();
    let anchor_low = if ry >= 0.5 {
        fits_up || !fits_down
    } else {
        !fits_down && fits_up
    };
    (anchor_x, anchor_low)
}

fn rgba_f32(r: f32, g: f32, b: f32, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(
        (r.clamp(0.0, 1.0) * 255.0).round() as u8,
        (g.clamp(0.0, 1.0) * 255.0).round() as u8,
        (b.clamp(0.0, 1.0) * 255.0).round() as u8,
        (a.clamp(0.0, 1.0) * 255.0).round() as u8,
    )
}

fn mix_c32(base: (f32, f32, f32), tint: Color32, k: f32, alpha: f32) -> Color32 {
    let tr = tint.r() as f32 / 255.0;
    let tg = tint.g() as f32 / 255.0;
    let tb = tint.b() as f32 / 255.0;
    let inv = 1.0 - k;
    rgba_f32(
        base.0 * inv + tr * k,
        base.1 * inv + tg * k,
        base.2 * inv + tb * k,
        alpha,
    )
}

fn track_tint(app: &App) -> Option<Color32> {
    app.art_key
        .as_deref()
        .filter(|id| Some(*id) == app.current_id())
        .and_then(|_| app.track_art.as_ref().map(|a| a.accent))
}

fn paint_liquid_optics(
    ui: &Ui,
    rect: Rect,
    radius: f32,
    tint: Option<Color32>,
    light: bool,
    alpha: f32,
) {
    // Soft upper glass reflection strip strictly inset inside the anti-aliased boundary.
    let sheen_h = (rect.height() * 0.36).clamp(11.0, 32.0);
    let sheen = Rect::from_min_max(
        rect.min + vec2(2.0, 1.5),
        pos2(rect.right() - 2.0, rect.top() + sheen_h),
    );
    let sheen_col = rgba_f32(1.0, 1.0, 1.0, (if light { 0.34 } else { 0.065 }) * alpha);
    ui.painter()
        .rect_filled(sheen, (radius - 2.0).max(2.0), sheen_col);

    // Subtle dark outer hairline for separation on bright wallpapers (pure sub-pixel anti-aliased stroke).
    ui.painter().rect_stroke(
        rect,
        radius,
        egui::Stroke::new(0.9, rgba_f32(0.02, 0.04, 0.08, 0.38 * alpha)),
        egui::StrokeKind::Outside,
    );

    // Crisp outer specular rim & delicate inner bevel stroke.
    let rim_col = match tint {
        Some(w) => mix_c32(
            (1.0, 1.0, 1.0),
            w,
            0.24,
            (if light { 0.86 } else { 0.48 }) * alpha,
        ),
        None => rgba_f32(1.0, 1.0, 1.0, (if light { 0.86 } else { 0.48 }) * alpha),
    };
    ui.painter().rect_stroke(
        rect,
        radius,
        egui::Stroke::new(1.1, rim_col),
        egui::StrokeKind::Inside,
    );
    ui.painter().rect_stroke(
        rect.shrink(1.1),
        (radius - 1.1).max(1.0),
        egui::Stroke::new(
            0.8,
            rgba_f32(1.0, 1.0, 1.0, (if light { 0.35 } else { 0.14 }) * alpha),
        ),
        egui::StrokeKind::Inside,
    );
}

fn paint_liquid_pill_glass(app: &App, ui: &Ui, rect: Rect, radius: f32, alpha: f32) {
    let alpha = alpha.clamp(0.0, 1.0);
    if alpha <= 0.001 {
        return;
    }
    let light = theme::light();
    let user_op = (app.mini.pill_opacity / 100.0).clamp(0.10, 1.0);
    let tint = track_tint(app);
    let body_a = if light {
        (0.84 + user_op * 0.14).clamp(0.75, 0.98) * alpha
    } else {
        (0.78 + user_op * 0.16).clamp(0.70, 0.96) * alpha
    };
    let base_col = match (light, tint) {
        (true, Some(w)) => mix_c32((0.965, 0.973, 0.988), w, 0.08, body_a),
        (true, None) => rgba_f32(0.965, 0.973, 0.988, body_a),
        (false, Some(w)) => mix_c32((0.063, 0.075, 0.106), w, 0.10, body_a),
        (false, None) => rgba_f32(0.063, 0.075, 0.106, body_a),
    };
    ui.painter().rect_filled(rect, radius, base_col);
    paint_liquid_optics(ui, rect, radius, tint, light, alpha);
}

fn paint_liquid_card_glass(
    app: &mut App,
    ui: &mut Ui,
    rect: Rect,
    card: Rect,
    radius: f32,
    alpha: f32,
) {
    let alpha = alpha.clamp(0.0, 1.0);
    if alpha <= 0.001 {
        return;
    }
    let light = theme::light();
    let user_op = (app.mini.pill_opacity / 100.0).clamp(0.10, 1.0);
    let tint = track_tint(app);
    let body_a = if light {
        (0.86 + user_op * 0.12).clamp(0.78, 0.98) * alpha
    } else {
        (0.82 + user_op * 0.14).clamp(0.74, 0.97) * alpha
    };
    let base_col = match (light, tint) {
        (true, Some(w)) => mix_c32((0.965, 0.973, 0.988), w, 0.08, body_a),
        (true, None) => rgba_f32(0.965, 0.973, 0.988, body_a),
        (false, Some(w)) => mix_c32((0.063, 0.075, 0.106), w, 0.10, body_a),
        (false, None) => rgba_f32(0.063, 0.075, 0.106, body_a),
    };
    ui.painter().rect_filled(rect, radius, base_col);

    // Subtle album-art ambient bleed inside the expanded Liquid Glass card only
    if app.mini.cover_bg && app.mini.cover_opacity > 0.0 {
        let covered = app
            .art_key
            .as_deref()
            .filter(|id| Some(*id) == app.current_id())
            .zip(app.track_art.as_ref());
        match covered {
            Some((id, art)) if app.mini.cover_tex.as_ref().is_none_or(|(key, _)| key != id) => {
                let image = egui::ColorImage::from_rgba_unmultiplied(
                    [crate::art::SIZE as usize; 2],
                    &art.rgba,
                );
                let tex =
                    ui.ctx()
                        .load_texture("mini-cover-blur", image, egui::TextureOptions::LINEAR);
                app.mini.cover_tex = Some((id.to_owned(), tex));
            }
            None => app.mini.cover_changed(),
            _ => {}
        }
        if let Some(t) = app.current() {
            let art_share = ((app.mini.cover_opacity / 100.0).clamp(0.0, 1.0) * 0.18) * alpha;
            if art_share > 0.001 {
                let mut art = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                art.set_clip_rect(rect.intersect(ui.clip_rect()));
                if let Some((_, tex)) = &app.mini.cover_tex {
                    let aspect = rect.width() / rect.height().max(1.0);
                    let size = if aspect >= 1.0 {
                        vec2(1.0, 1.0 / aspect)
                    } else {
                        vec2(aspect, 1.0)
                    };
                    let uv = Rect::from_center_size(pos2(0.5, 0.5), size);
                    egui::Image::from_texture(tex)
                        .uv(uv)
                        .corner_radius(radius)
                        .tint(Color32::WHITE.gamma_multiply(art_share))
                        .paint_at(&art, rect);
                } else {
                    let sharp = 1.0 - (app.mini.cover_blur / 10.0).clamp(0.0, 1.0);
                    if sharp > 0.01 {
                        let art_rect = rect.intersect(card);
                        let c = if light {
                            Color32::from_gray(224)
                        } else {
                            Color32::from_gray(135)
                        };
                        widgets::paint_cover_fill(
                            &art,
                            art_rect,
                            &t.thumbs,
                            c.gamma_multiply(sharp * art_share * 0.65),
                        );
                    }
                }
            }
        }
    }

    paint_liquid_optics(ui, rect, radius, tint, light, alpha);
}

fn paint_liquid_glass(app: &mut App, ui: &mut Ui, rect: Rect, card: Rect, radius: f32, grow: f32) {
    if grow <= 0.01 {
        paint_liquid_pill_glass(app, ui, rect, radius, 1.0);
    } else if grow >= 0.99 {
        paint_liquid_card_glass(app, ui, rect, card, radius, 1.0);
    } else {
        paint_liquid_pill_glass(app, ui, rect, radius, 1.0 - grow);
        paint_liquid_card_glass(app, ui, rect, card, radius, grow);
    }
}

/// Crisp anti-aliased inner sunken Liquid Glass panel for the expanded card's lyrics stage.
fn paint_liquid_glass_panel(ui: &Ui, rect: Rect, radius: f32, tint: Color32) {
    let light = theme::light();
    let panel_bg = if light {
        mix_c32((0.96, 0.97, 0.99), tint, 0.05, 0.55)
    } else {
        mix_c32((1.0, 1.0, 1.0), tint, 0.08, 0.055)
    };
    let panel_rim = rgba_f32(1.0, 1.0, 1.0, if light { 0.68 } else { 0.16 });
    ui.painter().rect_filled(rect, radius, panel_bg);
    ui.painter().rect_stroke(
        rect,
        radius,
        egui::Stroke::new(1.0, panel_rim),
        egui::StrokeKind::Inside,
    );
}

fn glass_circle_btn(
    ui: &mut Ui,
    center: Pos2,
    diameter: f32,
    active: bool,
    prominent: bool,
    accent: Color32,
    id: egui::Id,
    name: &str,
) -> egui::Response {
    let rect = Rect::from_center_size(center, Vec2::splat(diameter));
    let resp = named(ui.interact(rect, id, Sense::click()), name)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let h = theme::anim_bool(ui.ctx(), id.with("h"), resp.hovered(), 0.12);
    let down = resp.is_pointer_button_down_on();
    let r = (diameter * 0.5) * if down { 0.93 } else { 1.0 + 0.04 * h };
    let light = theme::light();
    let (fill, rim) = if active {
        (
            theme::with_alpha(
                accent,
                if light {
                    0.30 + 0.12 * h
                } else {
                    0.26 + 0.10 * h
                },
            ),
            rgba_f32(1.0, 1.0, 1.0, if light { 0.80 } else { 0.56 + 0.14 * h }),
        )
    } else if prominent {
        (
            rgba_f32(
                1.0,
                1.0,
                1.0,
                if light {
                    0.65 + 0.16 * h
                } else {
                    0.24 + 0.12 * h
                },
            ),
            rgba_f32(1.0, 1.0, 1.0, if light { 0.82 } else { 0.58 + 0.14 * h }),
        )
    } else {
        (
            rgba_f32(
                1.0,
                1.0,
                1.0,
                if light {
                    0.36 + 0.18 * h
                } else {
                    0.10 + 0.10 * h
                },
            ),
            rgba_f32(
                1.0,
                1.0,
                1.0,
                if light {
                    0.62 + 0.18 * h
                } else {
                    0.26 + 0.18 * h
                },
            ),
        )
    };
    ui.painter().circle_filled(center, r, fill);
    ui.painter().circle_stroke(
        center,
        r,
        egui::Stroke::new(if prominent { 1.15 } else { 0.95 }, rim),
    );
    ui.painter().circle_stroke(
        center,
        (r - 1.0).max(1.0),
        egui::Stroke::new(0.6, rgba_f32(1.0, 1.0, 1.0, 0.10 + 0.08 * h)),
    );
    widgets::focus_ring(ui, &resp, rect, diameter * 0.5);
    resp
}

fn draw_live_eq(ui: &Ui, rect: Rect, now: f64, playing: bool, accent: Color32) {
    let bars = 4;
    let bar_w = 2.4;
    let gap = ((rect.width() - bars as f32 * bar_w) / (bars - 1) as f32).max(1.2);
    for i in 0..bars {
        let phase = now * (6.2 + i as f64 * 1.15) + i as f64 * 1.4;
        let k = if playing {
            0.28 + 0.72 * ((phase.sin() * 0.5 + 0.5) as f32)
        } else {
            0.22
        };
        let bh = (rect.height() * k).clamp(3.0, rect.height());
        let x = rect.left() + i as f32 * (bar_w + gap);
        let r = Rect::from_min_max(pos2(x, rect.bottom() - bh), pos2(x + bar_w, rect.bottom()));
        let col = if playing { accent } else { theme::text_faint() };
        ui.painter().rect_filled(r, bar_w * 0.5, col);
    }
    if playing {
        super::pace::repaint_after(ui.ctx(), Duration::from_millis(33));
    }
}

/// One timed piece inside a display word so syllable-synced providers never split mid-word across rows.
#[derive(Clone, Debug, PartialEq)]
struct PillWordSlice {
    start_ms: i32,
    end_ms: i32,
    text: String,
}

#[derive(Clone, Debug, PartialEq)]
struct PillDisplayWord {
    slices: Vec<PillWordSlice>,
    plain: String,
}

#[derive(Clone, Debug)]
struct PillVocalLine {
    sig: u64,
    text: String,
    words: Vec<PillDisplayWord>,
    t_ms: f64,
    next_ms: Option<u64>,
}

enum PillDisplayState {
    Vocals(PillVocalLine),
    Instrumental { progress: f32, next_ms: Option<u64> },
    CompactIdle,
}

enum PillTimeline<'a> {
    Vocals(
        &'a crate::lyrics::Line,
        Option<&'a crate::lyrics::Line>,
        Option<i32>,
    ),
    Instrumental {
        progress: f32,
        end_ms: i32,
    },
    Idle,
}

/// Duration of silence before the collapsed pill treats an intro, interlude, or outro as having no lyrics.
const NO_LYRIC_GAP_MS: i32 = 5_000;

fn vocal_line_end_ms(line: &crate::lyrics::Line, next_vocal: Option<&crate::lyrics::Line>) -> i32 {
    if line.dur > 0 {
        return line.end();
    }
    if let Some(pe) = line
        .parts
        .iter()
        .map(|p| p.start.saturating_add(if p.dur > 0 { p.dur } else { 600 }))
        .max()
        .filter(|&e| e > line.start)
    {
        return pe;
    }
    let est = (line.text.chars().count() as i32 * 110).clamp(1_800, 5_500);
    let raw = line.start.saturating_add(est);
    next_vocal.map_or(raw, |n| raw.min(n.start))
}

fn pill_title_artist_label(app: &App) -> String {
    match app.current() {
        Some(t) => {
            let title = widgets::song_name(&t.title, t.explicit);
            let artist = t.artist_line();
            let artist = artist.trim();
            if artist.is_empty() {
                title.into_owned()
            } else {
                format!("{title} - {artist}")
            }
        }
        None => crate::tr!("player-nothing-playing").to_owned(),
    }
}

/// Computes whether `t_ms` is inside a vocal line, a >= 5s intro/interlude instrumental break,
/// or idle/outro (> 5s after the final vocal line).
fn pill_timeline_at(lyrics: &crate::lyrics::Lyrics, t_ms: i32) -> PillTimeline<'_> {
    let Some(first_vocal) = lyrics
        .lines
        .iter()
        .find(|l| !l.instrumental && !l.text.trim().is_empty())
    else {
        return PillTimeline::Idle;
    };
    if t_ms < first_vocal.start {
        if first_vocal.start >= NO_LYRIC_GAP_MS && t_ms >= 0 {
            let progress = (t_ms as f32 / first_vocal.start.max(1) as f32).clamp(0.0, 1.0);
            return PillTimeline::Instrumental {
                progress,
                end_ms: first_vocal.start,
            };
        }
        let second_vocal = lyrics
            .lines
            .iter()
            .filter(|l| !l.instrumental && !l.text.trim().is_empty())
            .nth(1);
        return PillTimeline::Vocals(first_vocal, second_vocal, Some(first_vocal.start));
    }
    let Some(v_idx) = lyrics
        .lines
        .iter()
        .rposition(|l| !l.instrumental && !l.text.trim().is_empty() && l.start <= t_ms)
    else {
        return PillTimeline::Idle;
    };
    let line = &lyrics.lines[v_idx];
    let next_vocal = lyrics.lines[v_idx + 1..]
        .iter()
        .find(|l| !l.instrumental && !l.text.trim().is_empty());
    let end = vocal_line_end_ms(line, next_vocal);
    match next_vocal {
        Some(n) => {
            let gap = n.start.saturating_sub(end);
            if gap < NO_LYRIC_GAP_MS {
                PillTimeline::Vocals(line, Some(n), Some(n.start))
            } else {
                let hold_end = end.saturating_add(1_000).min(n.start);
                if t_ms <= hold_end {
                    PillTimeline::Vocals(line, Some(n), Some(hold_end))
                } else {
                    let progress = ((t_ms - hold_end) as f32 / (n.start - hold_end).max(1) as f32)
                        .clamp(0.0, 1.0);
                    PillTimeline::Instrumental {
                        progress,
                        end_ms: n.start,
                    }
                }
            }
        }
        None => {
            let hold_end = end.saturating_add(NO_LYRIC_GAP_MS);
            if t_ms <= hold_end {
                PillTimeline::Vocals(line, None, Some(hold_end))
            } else {
                PillTimeline::Idle
            }
        }
    }
}

fn build_pill_display_words(
    line: &crate::lyrics::Line,
    next_vocal: Option<&crate::lyrics::Line>,
) -> Vec<PillDisplayWord> {
    let mut slices: Vec<PillWordSlice> = Vec::new();
    let active_parts: Vec<&crate::lyrics::Part> =
        if line.parts.iter().any(|p| !p.bg && !p.text.is_empty()) {
            line.parts
                .iter()
                .filter(|p| !p.bg && !p.text.is_empty())
                .collect()
        } else {
            line.parts.iter().filter(|p| !p.text.is_empty()).collect()
        };
    if !active_parts.is_empty() {
        let n_parts = active_parts.len();
        for (idx, part) in active_parts.iter().enumerate() {
            let mut norm = String::with_capacity(part.text.len());
            let mut last_ws = false;
            for ch in part.text.chars() {
                if ch.is_whitespace() {
                    if !last_ws {
                        norm.push(' ');
                        last_ws = true;
                    }
                } else {
                    norm.push(ch);
                    last_ws = false;
                }
            }
            if !norm.is_empty() {
                let end_ms = if part.dur > 45 {
                    part.start.saturating_add(part.dur)
                } else if idx + 1 < n_parts && active_parts[idx + 1].start > part.start {
                    active_parts[idx + 1].start
                } else if line.dur > 0 && line.end() > part.start {
                    line.end()
                } else if let Some(n) = next_vocal
                    && n.start > part.start
                {
                    part.start
                        .saturating_add((n.start - part.start).clamp(180, 1_200))
                } else {
                    part.start.saturating_add(450)
                };
                slices.push(PillWordSlice {
                    start_ms: part.start,
                    end_ms,
                    text: norm,
                });
            }
        }
        let min_s = slices.iter().map(|s| s.start_ms).min().unwrap_or(0);
        let max_s = slices.iter().map(|s| s.start_ms).max().unwrap_or(0);
        if slices.len() > 1 && max_s - min_s < 180 {
            slices.clear();
        }
    }
    if slices.is_empty() {
        let norm = normalize_single_line_lyric(&line.text);
        let dur_ms = if line.dur > 0 {
            line.dur
        } else if let Some(n) = next_vocal {
            n.start.saturating_sub(line.start).clamp(800, 6_500)
        } else {
            4_000
        };
        for p in spread(&norm, line.start, dur_ms) {
            slices.push(PillWordSlice {
                start_ms: p.start,
                end_ms: p.start.saturating_add(p.dur.max(40)),
                text: p.text,
            });
        }
    }
    let mut words: Vec<PillDisplayWord> = Vec::new();
    let mut cur_slices: Vec<PillWordSlice> = Vec::new();
    let mut cur_plain = String::new();
    for sl in slices {
        let ends_ws = sl.text.ends_with(char::is_whitespace);
        cur_plain.push_str(&sl.text);
        cur_slices.push(sl);
        if ends_ws && !cur_plain.trim().is_empty() {
            words.push(PillDisplayWord {
                slices: std::mem::take(&mut cur_slices),
                plain: std::mem::take(&mut cur_plain),
            });
        }
    }
    if !cur_slices.is_empty() && !cur_plain.trim().is_empty() {
        words.push(PillDisplayWord {
            slices: cur_slices,
            plain: cur_plain,
        });
    }
    words
}

fn join_word_slice_text(words: &[PillDisplayWord]) -> String {
    let mut out = String::new();
    for w in words {
        out.push_str(&w.plain);
    }
    out.trim().to_owned()
}

/// Splits `words` into two balanced centered rows so both lines have nearly equal rendered width.
fn split_balanced_two_lines(
    words: &[PillDisplayWord],
    measure: impl Fn(&str) -> f32,
) -> Option<(usize, f32, f32)> {
    if words.len() < 2 {
        return None;
    }
    let mut best: Option<(usize, f32, f32, f32, f32)> = None;
    for split in 1..words.len() {
        let left = join_word_slice_text(&words[..split]);
        let right = join_word_slice_text(&words[split..]);
        if left.is_empty() || right.is_empty() {
            continue;
        }
        let wl = measure(&left);
        let wr = measure(&right);
        let max_w = wl.max(wr);
        let diff = (wl - wr).abs();
        let better = match best {
            None => true,
            Some((_, bw_max, bw_diff, _, _)) => {
                if (max_w - bw_max).abs() <= 4.0 {
                    diff < bw_diff
                } else {
                    max_w < bw_max
                }
            }
        };
        if better {
            best = Some((split, max_w, diff, wl, wr));
        }
    }
    best.map(|(k, _, _, wl, wr)| (k, wl, wr))
}

/// Resolves what the collapsed pill should show: synchronized word-by-word lyrics, an instrumental
/// filling-note break indicator, or compact minimum capsule state.
fn active_pill_state(app: &mut App, now: f64) -> PillDisplayState {
    let Some((id, set)) = app.lyrics.as_ref() else {
        return PillDisplayState::CompactIdle;
    };
    let Some(lyrics) = app.lyric_prefs.choose(id, set).and_then(|p| set.get(p)) else {
        return PillDisplayState::CompactIdle;
    };
    if lyrics.sync == crate::lyrics::Sync::None {
        return PillDisplayState::CompactIdle;
    }
    let playing = app.playing();
    let speed = app.audio.status.speed().max(0.25) as f64;
    let pos = app.audio.status.position_smooth().as_secs_f64()
        - app.audio.status.lyric_latency().as_secs_f64();
    let pos = app
        .lyric_clock
        .tick(pos, playing, now, app.audio.status.speed() as f64);
    let t = pos
        - app.lyric_prefs.offset(
            id,
            lyrics.provider,
            lyrics.sync == crate::lyrics::Sync::Word,
        );
    let t_ms_f = t * 1000.0;
    let t_ms = t_ms_f as i32;
    let (roman, _) = super::nowplaying::decorations(
        true,
        false,
        &app.lyric_prefs.target,
        app.lyrics_extras.as_ref(),
        id,
        lyrics,
    );
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        id.hash(&mut h);
        lyrics.provider.key().hash(&mut h);
        "lucid-latin-v3".hash(&mut h);
        super::nowplaying::hash_roman(&roman, &mut h);
        h.finish()
    };
    if app.mini.pill_lyric_key != key || app.mini.pill_lyric_lines.is_none() {
        app.mini.pill_lyric_key = key;
        app.mini.pill_lyric_lines = Some(latin_only_lyrics(lyrics, &roman));
    }
    let Some(full) = app.mini.pill_lyric_lines.as_ref() else {
        return PillDisplayState::CompactIdle;
    };
    match pill_timeline_at(full, t_ms) {
        PillTimeline::Vocals(line, next_vocal, hold_end) => {
            let text = normalize_single_line_lyric(&line.text);
            if text.is_empty() {
                return PillDisplayState::CompactIdle;
            }
            let sig = {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                key.hash(&mut h);
                line.start.hash(&mut h);
                text.hash(&mut h);
                h.finish()
            };
            let words = build_pill_display_words(line, next_vocal);
            let next_ms = if playing {
                let mut min_delta = i32::MAX;
                if let Some(end) = hold_end
                    && end > t_ms
                {
                    min_delta = min_delta.min(end - t_ms);
                }
                let mut active_word = false;
                for w in &words {
                    for sl in &w.slices {
                        if t_ms_f >= sl.start_ms as f64 - 16.0 && t_ms_f <= sl.end_ms as f64 + 16.0
                        {
                            active_word = true;
                        } else if sl.start_ms > t_ms {
                            min_delta = min_delta.min(sl.start_ms - t_ms);
                        }
                    }
                }
                if active_word {
                    Some(16)
                } else if min_delta < i32::MAX {
                    Some(((min_delta.max(1) as f64 / speed).round() as u64).clamp(16, 250))
                } else {
                    None
                }
            } else {
                None
            };
            app.mini.pill_lyric_words = Some((sig, line.clone()));
            PillDisplayState::Vocals(PillVocalLine {
                sig,
                text,
                words,
                t_ms: t_ms_f,
                next_ms,
            })
        }
        PillTimeline::Instrumental { progress, end_ms } => {
            let next_ms = if playing && end_ms > t_ms {
                Some(16)
            } else {
                None
            };
            PillDisplayState::Instrumental { progress, next_ms }
        }
        PillTimeline::Idle => PillDisplayState::CompactIdle,
    }
}

fn draw_filling_note(
    ui: &mut Ui,
    center: Pos2,
    size: f32,
    progress: f32,
    accent: Color32,
    playing: bool,
) {
    let p = progress.clamp(0.0, 1.0);
    let box_rect = Rect::from_center_size(center, Vec2::splat(size));
    let dim_col = theme::text_faint().gamma_multiply(0.45);
    icon_at(ui, center, icon::MUSIC, size, dim_col);
    if p > 0.01 {
        let fill_top = egui::lerp(box_rect.bottom()..=box_rect.top(), p);
        let clip = Rect::from_min_max(pos2(box_rect.left(), fill_top), box_rect.max)
            .intersect(ui.clip_rect());
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(box_rect));
        child.set_clip_rect(clip);
        let fill_col = if playing {
            accent
        } else {
            theme::text().gamma_multiply(0.85)
        };
        icon_at(&child, center, icon::MUSIC, size, fill_col);
    }
}

fn paint_pill_karaoke_row(
    ui: &Ui,
    words: &[PillDisplayWord],
    center: Pos2,
    font: &egui::FontId,
    t_ms: f64,
    accent: Color32,
    max_w: f32,
) {
    if words.is_empty() {
        return;
    }
    let last_idx = words.len() - 1;
    let mut laid: Vec<(i32, i32, std::sync::Arc<egui::Galley>)> = Vec::new();
    let mut total_w = 0.0_f32;
    let mut max_h = 0.0_f32;
    for (wi, w) in words.iter().enumerate() {
        let last_si = w.slices.len().saturating_sub(1);
        for (si, sl) in w.slices.iter().enumerate() {
            let piece = if wi == last_idx && si == last_si {
                sl.text.trim_end()
            } else {
                sl.text.as_str()
            };
            if piece.is_empty() {
                continue;
            }
            // PLACEHOLDER lets `Painter::galley`'s colour decide each draw.
            let g =
                ui.painter()
                    .layout_no_wrap(piece.to_owned(), font.clone(), Color32::PLACEHOLDER);
            total_w += g.size().x;
            max_h = max_h.max(g.size().y);
            laid.push((sl.start_ms, sl.end_ms, g));
        }
    }
    if laid.is_empty() {
        return;
    }
    if total_w > max_w + 4.0 {
        // Long unbreakable token fallback: center single elided galley cleanly.
        let line_text = join_word_slice_text(words);
        let g = widgets::galley(ui, &line_text, font.clone(), theme::text(), max_w);
        ui.painter()
            .galley(center - g.size() * 0.5, g, theme::text());
        return;
    }
    let light = theme::light();
    let ink = if light {
        Color32::from_rgb(18, 18, 22)
    } else {
        Color32::WHITE
    };
    let dim_col = theme::with_alpha(ink, if light { 0.32 } else { 0.28 });
    let base_clip = ui.clip_rect();
    let draw = |pos: Pos2, g: &std::sync::Arc<egui::Galley>, x0: f32, x1: f32, col: Color32| {
        if x1 <= x0 {
            return;
        }
        let mut p = ui.painter().clone();
        p.set_clip_rect(
            Rect::from_min_max(pos2(x0, pos.y - 3.0), pos2(x1, pos.y + g.size().y + 3.0))
                .intersect(base_clip),
        );
        p.galley(pos, g.clone(), col);
    };
    let mut x = center.x - total_w * 0.5;
    let y = center.y - max_h * 0.5;
    for (start_ms, end_ms, g) in laid {
        let sz = g.size();
        let dur = f64::from((end_ms - start_ms).max(80));
        let raw_p =
            ((t_ms - (f64::from(start_ms) - dur * 0.08)) / (dur * 1.12)).clamp(0.0, 1.0) as f32;
        let smooth = raw_p * raw_p * (3.0 - 2.0 * raw_p);
        let pos = pos2(x, y - 1.65 * smooth);
        let (x0, x1) = (x, x + sz.x);

        let singing = t_ms >= f64::from(start_ms) - 40.0 && t_ms <= f64::from(end_ms) + 320.0;
        if singing {
            let glow = if t_ms <= f64::from(end_ms) {
                smooth
            } else {
                (1.0 - ((t_ms - f64::from(end_ms)) / 320.0) as f32).clamp(0.0, 1.0)
            };
            if glow > 0.02 {
                let reach = x0 + sz.x * raw_p.max(0.15);
                let col = theme::with_alpha(accent, 0.32 * glow);
                draw(pos + vec2(0.0, 0.5), &g, x0, reach, col);
                draw(pos - vec2(0.0, 0.5), &g, x0, reach, col);
            }
        }
        if raw_p <= 0.001 {
            draw(pos, &g, x0, x1, dim_col);
        } else if raw_p >= 0.999 {
            draw(pos, &g, x0, x1, ink);
        } else {
            draw(pos, &g, x0, x1, dim_col);
            let edge = (sz.x * 0.30).clamp(7.0, 18.0);
            let head = x0 - edge * 0.3 + (sz.x + edge * 1.3) * raw_p;
            let solid_end = (head - edge * 0.5).clamp(x0, x1);
            draw(pos, &g, x0, solid_end, ink);
            let band = edge / 4.0;
            for (i, a) in [0.86_f32, 0.68, 0.50, 0.36].into_iter().enumerate() {
                let bx0 = (head - edge * 0.5 + band * i as f32).clamp(x0, x1);
                let bx1 = (bx0 + band).clamp(x0, x1);
                draw(pos, &g, bx0, bx1, theme::with_alpha(ink, a));
            }
        }
        x += sz.x;
    }
}

/// The pill: cover in a progress ring with live lyrics or song title; opens directly to the
/// Liquid Glass card, collapses smoothly with spring physics when the pointer leaves, and re-expands on hover.
pub fn pill(app: &mut App, ui: &mut Ui, _frame: &eframe::Frame, now: f64) {
    let ctx = ui.ctx().clone();
    let r = ctx.content_rect();
    if app.mini.entered_at == f64::NEG_INFINITY {
        app.mini.entered_at = now;
    }
    // Escape with the card's menu open closes just the menu.
    if app.mini.card
        && ctx.input(|i| i.key_pressed(egui::Key::Escape))
        && !egui::Popup::is_any_open(&ctx)
    {
        app.mini.set_card(&ctx, false);
    }
    let card_on = app.mini.card;
    if !card_on && app.mini.pill_two_lines && !app.mini.tall && app.mini.switch.is_none() {
        // A two-row pill is taller than the one-row window: make room for it.
        app.mini.up = false;
        app.mini.anchor_low = false;
        app.mini.tall = true;
        app.mini.limits(&ctx, true);
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(CARD_WINDOW));
    }
    if !card_on && !app.seek_wheel.seeking() {
        app.seek_drag = None;
    }
    let tall = r.height() >= CARD_WINDOW.y - 1.0;
    if app.mini.tall && app.mini.switch.is_none() {
        if tall {
            app.mini.grown = true;
        } else {
            app.mini.limits(&ctx, true);
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(CARD_WINDOW));
            ctx.request_repaint_after(Duration::from_millis(16));
        }
    }
    if card_on && tall && app.mini.up && !app.mini.lifted {
        app.mini.lift(&ctx, true);
    }
    let ready = app.mini.grown && (app.mini.lifted || !app.mini.up);
    let target_open = card_on && ready;

    let toast = app
        .toast
        .as_ref()
        .filter(|_| !app.mini.card)
        .map(|(msg, _)| msg.clone());
    if app.toast.is_some() {
        ctx.request_repaint_after(Duration::from_millis(500));
    }

    // Single source of truth for collapsed pill mode (word karaoke, balanced 2-line wrap,
    // instrumental progress note, or smallest compact capsule).
    let credit = pill_credit(app);
    let pill_state = if toast.is_none() && credit.is_none() {
        active_pill_state(app, now)
    } else {
        PillDisplayState::CompactIdle
    };
    if !target_open && app.playing() {
        let next_ms = match &pill_state {
            PillDisplayState::Vocals(v) => v.next_ms,
            PillDisplayState::Instrumental { next_ms, .. } => *next_ms,
            PillDisplayState::CompactIdle => None,
        };
        if let Some(ms) = next_ms {
            ctx.request_repaint_after(Duration::from_millis(ms));
        }
        if matches!(pill_state, PillDisplayState::Vocals(_)) {
            ctx.request_repaint();
        }
    }

    const SINGLE_LINE_MAX_W: f32 = PILL_OPEN - 64.0;
    let info_text = if let Some(msg) = &toast {
        Some((normalize_single_line_lyric(msg), 12.0_f32))
    } else if let Some(c_credit) = &credit {
        let txt = super::karaoke::unison_parts(c_credit)
            .into_iter()
            .map(|(text, _)| text)
            .collect::<Vec<_>>()
            .join(" · ");
        Some((normalize_single_line_lyric(&txt), 12.0_f32))
    } else {
        None
    };

    let row_font_sz: f32;
    let mut split_idx: Option<usize> = None;
    let (pill_text, desired_pill_w, desired_pill_h) = if let Some((msg, sz)) = &info_text {
        row_font_sz = *sz;
        let measured = ui
            .painter()
            .layout_no_wrap(msg.clone(), theme::semibold(*sz), theme::text())
            .size()
            .x;
        app.mini.pill_two_lines = false;
        (
            msg.clone(),
            compute_pill_width(measured, false),
            PILL_HEIGHT,
        )
    } else {
        match &pill_state {
            PillDisplayState::Vocals(voc) => {
                let single_w = ui
                    .painter()
                    .layout_no_wrap(voc.text.clone(), theme::semibold(13.0), theme::text())
                    .size()
                    .x;
                if single_w <= SINGLE_LINE_MAX_W || voc.words.len() < 2 {
                    row_font_sz = 13.0;
                    app.mini.pill_two_lines = false;
                    (
                        voc.text.clone(),
                        compute_pill_width(single_w, false),
                        PILL_HEIGHT,
                    )
                } else {
                    let measure = |s: &str, sz: f32| {
                        ui.painter()
                            .layout_no_wrap(s.to_owned(), theme::semibold(sz), theme::text())
                            .size()
                            .x
                    };
                    let mut chosen = (12.0_f32, None::<(usize, f32, f32)>);
                    for &cand_sz in &[12.0_f32, 11.2, 10.5] {
                        if let Some((k, wl, wr)) =
                            split_balanced_two_lines(&voc.words, |s| measure(s, cand_sz))
                        {
                            chosen = (cand_sz, Some((k, wl, wr)));
                            if wl.max(wr) <= SINGLE_LINE_MAX_W {
                                break;
                            }
                        }
                    }
                    if let Some((k, wl, wr)) = chosen.1 {
                        row_font_sz = chosen.0;
                        split_idx = Some(k);
                        app.mini.pill_two_lines = true;
                        let w = compute_pill_width(wl.max(wr), false);
                        (voc.text.clone(), w, PILL_TWO_LINE_HEIGHT)
                    } else {
                        row_font_sz = 13.0;
                        app.mini.pill_two_lines = false;
                        (
                            voc.text.clone(),
                            compute_pill_width(single_w, false),
                            PILL_HEIGHT,
                        )
                    }
                }
            }
            PillDisplayState::Instrumental { .. } | PillDisplayState::CompactIdle => {
                let label = normalize_single_line_lyric(&pill_title_artist_label(app));
                let measured = ui
                    .painter()
                    .layout_no_wrap(label.clone(), theme::semibold(12.5), theme::text())
                    .size()
                    .x
                    .min(SINGLE_LINE_MAX_W - 18.0);
                row_font_sz = 12.5;
                app.mini.pill_two_lines = false;
                (label, compute_pill_width(measured, true), PILL_HEIGHT)
            }
        }
    };

    if app.mini.pill_line_cur != pill_text {
        if !app.mini.pill_line_cur.is_empty() {
            app.mini.pill_line_prev = std::mem::take(&mut app.mini.pill_line_cur);
        } else {
            app.mini.pill_line_prev.clear();
        }
        app.mini.pill_line_cur = pill_text.clone();
        app.mini.pill_line_at = now;
    }
    app.mini.pill_measured_w = desired_pill_w;

    let target_w = if target_open {
        CARD_SIZE.x
    } else {
        desired_pill_w
    };
    let target_h = if target_open {
        CARD_SIZE.y
    } else {
        desired_pill_h
    };
    let target_r = if target_open {
        CARD_RADIUS
    } else if desired_pill_h > PILL_HEIGHT + 1.0 {
        22.0
    } else {
        PILL_HEIGHT * 0.5
    };

    let dt = if app.mini.spring_last == f64::NEG_INFINITY {
        0.0
    } else {
        (now - app.mini.spring_last).clamp(0.0, 0.05) as f32
    };
    app.mini.spring_last = now;

    let moving_spring = if !ready {
        app.mini.spring_w = PILL_REST;
        app.mini.spring_h = PILL_HEIGHT;
        app.mini.spring_r = PILL_HEIGHT * 0.5;
        app.mini.vel_w = 0.0;
        app.mini.vel_h = 0.0;
        app.mini.vel_r = 0.0;
        app.mini.last_painted_shape = None;
        false
    } else if theme::anim_off() {
        app.mini.spring_w = target_w;
        app.mini.spring_h = target_h;
        app.mini.spring_r = target_r;
        app.mini.vel_w = 0.0;
        app.mini.vel_h = 0.0;
        app.mini.vel_r = 0.0;
        false
    } else {
        let collapsing = !target_open && (app.mini.spring_h - desired_pill_h).abs() > 1.0;
        let (k_w, c_w) = if target_open {
            (380.0, 30.0)
        } else if collapsing {
            (440.0, 36.0)
        } else {
            (300.0, 34.7)
        };
        let (k_h, c_h) = if target_open {
            (380.0, 30.0)
        } else if collapsing {
            (440.0, 36.0)
        } else {
            (300.0, 34.7)
        };
        let mw = step_spring(
            &mut app.mini.spring_w,
            &mut app.mini.vel_w,
            target_w,
            k_w,
            c_w,
            dt,
        );
        let mh = step_spring(
            &mut app.mini.spring_h,
            &mut app.mini.vel_h,
            target_h,
            k_h,
            c_h,
            dt,
        );
        let mr = step_spring(
            &mut app.mini.spring_r,
            &mut app.mini.vel_r,
            target_r,
            k_h,
            c_h,
            dt,
        );
        app.mini.spring_w = app.mini.spring_w.clamp(PILL_MIN_W, PILL_OPEN);
        app.mini.spring_h = app.mini.spring_h.clamp(PILL_HEIGHT, CARD_SIZE.y);
        app.mini.spring_r = app.mini.spring_r.clamp(PILL_HEIGHT * 0.5, CARD_RADIUS);
        let active = mw || mh || mr;
        if active {
            ctx.request_repaint();
        }
        active
    };

    if ready
        && !moving()
        && !ctx.input(|i| i.pointer.any_down())
        && !moving_spring
        && app.mini.switch.is_none()
    {
        app.mini
            .sync_screen_anchor(&ctx, app.mini.spring_w, app.mini.spring_h);
    }

    let low = app.mini.anchor_low;
    let alignment = app.mini.anchor_x;
    let cur_w = app.mini.spring_w;
    let cur_h = app.mini.spring_h;
    let radius = app.mini.spring_r;
    let grow = ((cur_h - desired_pill_h) / (CARD_SIZE.y - desired_pill_h).max(1.0)).clamp(0.0, 1.0);

    let left = egui::lerp(r.left() + 1.0..=r.right() - 1.0 - cur_w, alignment);
    let top = if low {
        r.bottom() - 1.0 - cur_h
    } else {
        r.top() + 1.0
    };
    let raw_rect = Rect::from_min_size(pos2(left, top), vec2(cur_w, cur_h));
    let ppp = ctx.pixels_per_point();
    let rect = if moving_spring && grow > 0.01 {
        raw_rect
    } else if moving_spring {
        // Keep vertical edge snapped to physical pixels so collapsed width glides never jitter vertically.
        let snapped_y = snap_rect(raw_rect, ppp);
        Rect::from_min_max(
            pos2(raw_rect.left(), snapped_y.top()),
            pos2(raw_rect.right(), snapped_y.bottom()),
        )
    } else {
        snap_rect(raw_rect, ppp)
    };
    let card_left = egui::lerp(r.left() + 1.0..=r.right() - 1.0 - CARD_SIZE.x, alignment);
    let card_top = if low {
        r.bottom() - 1.0 - CARD_SIZE.y
    } else {
        r.top() + 1.0
    };
    let card = snap_rect(
        Rect::from_min_size(pos2(card_left, card_top), CARD_SIZE),
        ppp,
    );

    let wanted_shape = (rect.expand(1.0).intersect(r), radius + 1.0);
    let apply_shape = if moving_spring
        && let Some((prev_r, prev_rad)) = app.mini.last_painted_shape
        && (wanted_shape.0.width() > prev_r.width() + 0.5
            || wanted_shape.0.height() > prev_r.height() + 0.5)
    {
        (prev_r, prev_rad)
    } else {
        wanted_shape
    };
    app.mini.shape_to(&ctx, apply_shape.0, apply_shape.1);

    let pointer_pos = crate::fullscreen::cursor_pos_in_window()
        .map(|(x, y)| {
            let ppp = ctx.pixels_per_point().max(0.5);
            pos2(x as f32 / ppp, y as f32 / ppp)
        })
        .or_else(|| ctx.input(|i| i.pointer.hover_pos()));
    let pointer_over = pointer_pos.is_some_and(|p| rect.contains(p));
    let pointer_down = ctx.input(|i| i.pointer.any_down());
    let popup_open = menu_open(app, &ctx) || egui::Popup::is_any_open(&ctx);
    let is_busy = moving()
        || pointer_down
        || app.seek_drag.is_some()
        || popup_open
        || app.mini.switch.is_some();

    if card_on {
        app.mini.pill_hover_at = None;
        if pointer_over {
            app.mini.hovered_since_enter = true;
            app.mini.card_leave_at = None;
        } else if app.mini.card_leave_at.is_none() {
            app.mini.card_leave_at = Some(now);
        }
        let since_enter = (now - app.mini.entered_at).max(0.0);
        let left_for = app.mini.card_leave_at.map_or(0.0, |t| (now - t).max(0.0));
        if should_auto_collapse(
            app.mini.card_locked,
            is_busy,
            pointer_over,
            app.mini.hovered_since_enter,
            since_enter,
            left_for,
        ) {
            app.mini.set_card(&ctx, false);
        } else if !app.mini.card_locked && !is_busy {
            if pointer_over {
                ctx.request_repaint_after(Duration::from_millis(60));
            } else {
                let remaining = if app.mini.hovered_since_enter {
                    CARD_LEAVE_DELAY - left_for
                } else {
                    CARD_ENTER_GRACE - since_enter
                };
                if remaining > 0.0 {
                    ctx.request_repaint_after(Duration::from_secs_f64(remaining.min(0.06) + 0.005));
                }
            }
        }
    } else if !is_busy {
        app.mini.card_leave_at = None;
        if pointer_over {
            let start = *app.mini.pill_hover_at.get_or_insert(now);
            let hovered_for = (now - start).max(0.0);
            if should_auto_expand(true, hovered_for, false) {
                app.mini.entered_at = now;
                app.mini.hovered_since_enter = true;
                app.mini.card_leave_at = None;
                app.mini.pill_hover_at = None;
                app.mini.set_card(&ctx, true);
            } else {
                ctx.request_repaint_after(Duration::from_secs_f64(
                    (PILL_HOVER_EXPAND_DELAY - hovered_for).max(0.016),
                ));
            }
        } else {
            app.mini.pill_hover_at = None;
        }
    }

    let wait = app.mini.card_at + 0.14 - ctx.input(|i| i.time);
    if app.mini.card && wait > 0.0 {
        ctx.request_repaint_after(Duration::from_secs_f64(wait));
    }
    let settled = if grow < 0.5 {
        grow <= 0.01 && !target_open
    } else {
        app.mini.card && grow >= 0.99 && !moving_spring && wait <= 0.0
    };
    let mut back = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    if !settled {
        back.disable();
    }
    let drag = titlebar::drag_strip(&back, rect, "mini");
    let name = app.current().map_or_else(
        || crate::tr!("player-nothing-playing").to_owned(),
        |t| widgets::song_name(&t.title, t.explicit).into_owned(),
    );
    let drag_resp = named(drag, &name);
    if drag_resp.double_clicked() {
        app.actions.push(Action::Mini(false));
    } else if !app.mini.card && drag_resp.clicked() {
        app.mini.entered_at = now;
        app.mini.hovered_since_enter = true;
        app.mini.card_leave_at = None;
        app.mini.pill_hover_at = None;
        app.mini.set_card(&ctx, true);
    }

    paint_liquid_glass(app, ui, rect, card, radius, grow);

    let mut inside = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    inside.set_clip_rect(rect.intersect(ui.clip_rect()));
    if !settled {
        inside.visuals_mut().disabled_alpha = 1.0;
        inside.disable();
    }
    if grow < 0.5 {
        inside.multiply_opacity((1.0 - grow * 2.0).clamp(0.0, 1.0));
        liquid_pill_row(
            app,
            &mut inside,
            rect,
            desired_pill_w,
            row_font_sz,
            &pill_state,
            info_text.as_ref().map(|(t, _)| t.as_str()),
            split_idx,
            now,
        );
    } else {
        inside.multiply_opacity((grow * 2.0 - 1.0).clamp(0.0, 1.0));
        liquid_card_body(app, &mut inside, card, now);
        card_right_click(app, &inside, card);
    }
    app.mini.last_painted_shape = Some(wanted_shape);
}

/// DynamicRust-proportioned compact pill (`38 px` or `56 px` when 2-line balanced): 22×22 circular cover with
/// thin progress ring, word-by-word karaoke sweep, balanced 2-line wrap, or filling music note indicator.
#[allow(clippy::too_many_arguments)]
fn liquid_pill_row(
    app: &mut App,
    ui: &mut Ui,
    rect: Rect,
    target_pill_w: f32,
    base_sz: f32,
    state: &PillDisplayState,
    info_text: Option<&str>,
    split_idx: Option<usize>,
    now: f64,
) {
    let track = app.current().cloned();
    let c = pos2(rect.left() + 9.0 + 11.0, rect.center().y);
    let accent = track_tint(app).unwrap_or_else(|| app.accent_color());
    let status = app.audio.status.clone();
    let total = song_length(app, track.as_ref());
    let frac = if total > 0.0 {
        (status.position_smooth().as_secs_f32() / total).clamp(0.0, 1.0)
    } else {
        0.0
    };
    ui.painter()
        .circle_stroke(c, 12.8, egui::Stroke::new(1.2, theme::glass(0.22)));
    if frac > 0.0 {
        let steps = ((frac * 44.0).ceil() as usize).max(2);
        let pts = (0..=steps).map(|i| {
            let a = -std::f32::consts::FRAC_PI_2
                + std::f32::consts::TAU * frac * i as f32 / steps as f32;
            c + vec2(a.cos(), a.sin()) * 12.8
        });
        ui.painter()
            .add(egui::Shape::Path(egui::epaint::PathShape::line(
                pts.collect(),
                egui::epaint::PathStroke::new(1.5, accent),
            )));
    }
    let art = Rect::from_center_size(c, Vec2::splat(22.0));
    match &track {
        Some(t) => paint_cover(ui, art, &t.thumbs, 11.0, 1.0),
        None => {
            ui.painter()
                .rect_filled(art, 11.0, theme::glass_panel(0.10));
            icon_at(ui, c, icon::MUSIC, 11.0, theme::text_faint());
        }
    }
    app.volume_wheel.cover(ui, art, true);
    if track.is_some() {
        let open_tip = if crate::i18n::current().starts_with("vi") {
            "Mở màn hình Đang phát"
        } else {
            "Open Now Playing"
        };
        let art_hit = named(
            ui.interact(art, ui.scope_id().with("lg-pill-art"), Sense::click()),
            open_tip,
        )
        .on_hover_text(open_tip)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
        if art_hit.clicked() {
            app.actions.push(Action::Mini(false));
            app.actions.push(Action::OpenNowPlaying(true));
        }
    }

    if let Some(info) = info_text {
        let x0 = c.x + 20.0;
        let lyric_area = Rect::from_min_max(
            pos2(x0, rect.top() + 2.0),
            pos2(rect.right() - 16.0, rect.bottom() - 2.0),
        );
        let max_w = (lyric_area.width() - 4.0).max(20.0);
        let g = fit_single_line_galley(ui, info, base_sz, theme::text(), max_w);
        ui.painter()
            .galley(lyric_area.center() - g.size() * 0.5, g, theme::text());
        return;
    }

    match state {
        PillDisplayState::Vocals(voc) => {
            let x0 = c.x + 20.0;
            let lyric_area = Rect::from_min_max(
                pos2(x0, rect.top() + 2.0),
                pos2(rect.right() - 16.0, rect.bottom() - 2.0),
            );
            // Lay out against the target width so mid-spring growth never swaps to ellipsis.
            let stable_max_w = (target_pill_w - 60.0).max(40.0);
            let mut text_ui = ui.new_child(egui::UiBuilder::new().max_rect(lyric_area));
            text_ui.set_clip_rect(lyric_area.intersect(ui.clip_rect()));
            let font = theme::semibold(base_sz);
            if let Some(k) = split_idx
                && k < voc.words.len()
            {
                let row_step = (base_sz * 0.72).max(8.5);
                paint_pill_karaoke_row(
                    &text_ui,
                    &voc.words[..k],
                    pos2(lyric_area.center().x, lyric_area.center().y - row_step),
                    &font,
                    voc.t_ms,
                    accent,
                    stable_max_w,
                );
                paint_pill_karaoke_row(
                    &text_ui,
                    &voc.words[k..],
                    pos2(lyric_area.center().x, lyric_area.center().y + row_step),
                    &font,
                    voc.t_ms,
                    accent,
                    stable_max_w,
                );
            } else {
                paint_pill_karaoke_row(
                    &text_ui,
                    &voc.words,
                    lyric_area.center(),
                    &font,
                    voc.t_ms,
                    accent,
                    stable_max_w,
                );
            }
        }
        PillDisplayState::Instrumental { progress, .. } => {
            let label = normalize_single_line_lyric(&pill_title_artist_label(app));
            let text_area = Rect::from_min_max(
                pos2(c.x + 18.0, rect.top() + 2.0),
                pos2((rect.right() - 32.0).max(c.x + 22.0), rect.bottom() - 2.0),
            );
            let stable_label_w = (target_pill_w - 72.0).max(30.0);
            let col = theme::text().gamma_multiply(0.92);
            let g = fit_single_line_galley(ui, &label, 12.5, col, stable_label_w);
            let mut text_ui = ui.new_child(egui::UiBuilder::new().max_rect(text_area));
            text_ui.set_clip_rect(text_area.intersect(ui.clip_rect()));
            text_ui
                .painter()
                .galley(text_area.center() - g.size() * 0.5, g, col);
            let ind_c = pos2((rect.right() - 18.0).max(c.x + 22.0), rect.center().y);
            draw_filling_note(ui, ind_c, 14.5, *progress, accent, app.playing());
        }
        PillDisplayState::CompactIdle => {
            let label = normalize_single_line_lyric(&pill_title_artist_label(app));
            let text_area = Rect::from_min_max(
                pos2(c.x + 18.0, rect.top() + 2.0),
                pos2((rect.right() - 32.0).max(c.x + 22.0), rect.bottom() - 2.0),
            );
            let stable_label_w = (target_pill_w - 72.0).max(30.0);
            let col = theme::text().gamma_multiply(0.92);
            let g = fit_single_line_galley(ui, &label, 12.5, col, stable_label_w);
            let mut text_ui = ui.new_child(egui::UiBuilder::new().max_rect(text_area));
            text_ui.set_clip_rect(text_area.intersect(ui.clip_rect()));
            text_ui
                .painter()
                .galley(text_area.center() - g.size() * 0.5, g, col);
            let ind_c = pos2((rect.right() - 18.0).max(c.x + 22.0), rect.center().y);
            if track.is_some() && app.playing() {
                let eq_rect = Rect::from_center_size(ind_c, vec2(14.0, 12.0));
                draw_live_eq(ui, eq_rect, now, true, accent);
            } else {
                icon_at(ui, ind_c, icon::MUSIC, 13.0, theme::text_faint());
            }
        }
    }
}

/// Unison's credit, when it's the pill's turn to show it.
fn pill_credit(app: &App) -> Option<crate::lyrics::UnisonCredit> {
    let (id, set) = app.lyrics.as_ref()?;
    let lyrics = app.lyric_prefs.choose(id, set).and_then(|p| set.get(p))?;
    if lyrics.sync == crate::lyrics::Sync::None {
        return None;
    }
    let pos = app.audio.status.position_smooth().as_secs_f64()
        - app.audio.status.lyric_latency().as_secs_f64();
    let off = app.lyric_prefs.offset(
        id,
        lyrics.provider,
        lyrics.sync == crate::lyrics::Sync::Word,
    );
    credit_due(app, lyrics, pos - off, off).and(lyrics.unison.clone())
}

/// Unison asks for its credit under the last line. The mini views show one line at a time,
/// so it gets its own turn: after the last sung line, or [`CREDIT_SECS`] before the song
/// ends or crossfades away if that comes first. Some: it's due, with the last line's end.
/// `t` is lyric time: the position less the lyrics' offset `off`.
fn credit_due(app: &App, lyrics: &crate::lyrics::Lyrics, t: f64, off: f64) -> Option<f64> {
    lyrics
        .unison
        .as_ref()
        .filter(|_| lyrics.provider.is_unison())?;
    // The renderer's last sung line, so the card's credits block is the one in focus.
    let last = lyrics.lines.iter().rev().find(|l| !l.instrumental)?;
    let (start, end) = (
        f64::from(last.start) / 1000.0,
        f64::from(last.end()) / 1000.0,
    );
    let len = f64::from(song_length(app, app.current()));
    // As the audio engine crossfades: in real time (more of the song when faster), and
    // only for songs longer than twice the fade.
    let speed = f64::from(app.audio.status.speed());
    let fade = if app.crossfade {
        f64::from(app.crossfade_secs) * speed
    } else {
        0.0
    };
    let fade = if len > 2.0 * fade { fade } else { 0.0 };
    let due = if len > 0.0 {
        end.min(len - fade - CREDIT_SECS * speed - off).max(start)
    } else {
        end
    };
    (t >= due).then_some(end)
}

/// One part of Unison's credit in the pill: a link, underlined on hover.
fn credit_link(
    ui: &Ui,
    pos: Pos2,
    text: &str,
    url: &str,
    font: egui::FontId,
    color: Color32,
    width: f32,
) {
    let g = widgets::galley(ui, text, font, color, width);
    let r = Rect::from_min_size(pos, g.size());
    let resp = ui.interact(r, ui.scope_id().with(("pill-unison", url)), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, text));
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter()
            .hline(r.x_range(), r.bottom() - 1.0, egui::Stroke::new(1.0, color));
    }
    if resp.clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
    }
    ui.painter().galley(pos, g.clone(), color);
    // The buttons squeeze it while the pointer is on the pill: the whole credit as a tip.
    widgets::tip_if_elided(ui, r, &g, text);
}

/// Characters allowed in Latin-only Liquid Glass mini player lyrics (ASCII, Latin Extended,
/// Vietnamese precomposed/combining diacritics, punctuation, whitespace, and note markers).
fn is_latin_char(c: char) -> bool {
    c.is_whitespace()
        || c <= '\u{024F}'
        || matches!(
            c as u32,
            0x0300..=0x036F
                | 0x1E00..=0x1EFF
                | 0x2000..=0x206F
                | 0x2C60..=0x2C7F
                | 0xA720..=0xA7FF
                | 0xAB30..=0xAB6F
                | 0x266A
                | 0x266B
        )
}

fn has_non_latin(s: &str) -> bool {
    s.chars().any(|c| !is_latin_char(c))
}

/// Converts lyrics to Latin-only text for the Liquid Glass mini player: keeps Latin/Vietnamese
/// lines, substitutes timed/untimed romanization or offline Korean/Chinese transliteration for
/// non-Latin lines, and hides lines that have no Latin form so non-Latin scripts never appear.
fn latin_only_lyrics(
    lyrics: &crate::lyrics::Lyrics,
    roman: &[Option<super::karaoke::Roman<'_>>],
) -> crate::lyrics::Lyrics {
    let mut out = lyrics.clone();
    let non_empty: Vec<&str> = out
        .lines
        .iter()
        .filter(|l| !l.instrumental && !l.text.trim().is_empty())
        .map(|l| l.text.as_str())
        .collect();
    let is_cantonese = lyrics
        .language
        .as_deref()
        .is_some_and(yourust_translit::is_cantonese_tag)
        || yourust_translit::looks_like_cantonese_lyrics(&non_empty);

    for (i, line) in out.lines.iter_mut().enumerate() {
        let r = roman.get(i).and_then(|x| x.as_ref());
        if line.instrumental || line.text.trim().is_empty() {
            line.romanization = None;
            line.timed_roman.clear();
            continue;
        }
        if has_non_latin(&line.text) {
            let part_start = line
                .parts
                .first()
                .map_or(line.start, |p| p.start.min(line.start));
            let part_end = line
                .parts
                .iter()
                .map(|p| p.start.saturating_add(p.dur.max(0)))
                .max()
                .unwrap_or(line.start);
            let eff_dur = if line.dur > 0 {
                line.dur
            } else {
                part_end.saturating_sub(part_start)
            };
            let can_spread = !line.parts.is_empty() && eff_dur >= 200;
            let replaced = match r {
                Some(super::karaoke::Roman::Timed(parts, text))
                    if !text.trim().is_empty() && !has_non_latin(text) =>
                {
                    line.text = (*text).to_owned();
                    line.parts = parts.to_vec();
                    true
                }
                Some(super::karaoke::Roman::Text(text))
                    if !text.trim().is_empty() && !has_non_latin(text) =>
                {
                    line.parts = if can_spread {
                        spread(text, part_start, eff_dur)
                    } else {
                        Vec::new()
                    };
                    line.text = (*text).to_owned();
                    true
                }
                _ => match yourust_translit::transliterate_line(&line.text, is_cantonese) {
                    Some(rom) if !rom.trim().is_empty() && !has_non_latin(&rom) => {
                        line.parts = if can_spread {
                            spread(&rom, part_start, eff_dur)
                        } else {
                            Vec::new()
                        };
                        line.text = rom;
                        true
                    }
                    _ => false,
                },
            };
            if !replaced {
                line.instrumental = true;
                line.text.clear();
                line.parts.clear();
            }
        }
        line.romanization = None;
        line.timed_roman.clear();
    }
    out
}

/// True when `t_ms` falls inside an active vocal line (false during intro, instrumental breaks,
/// unromanized non-Latin placeholders, or outro > 1.2s after a line ends).
fn has_active_vocal_lyric(lyrics: &crate::lyrics::Lyrics, t_ms: i32) -> bool {
    let Some(idx) = lyrics.lines.iter().rposition(|l| l.start <= t_ms) else {
        return false;
    };
    let line = &lyrics.lines[idx];
    if line.instrumental || line.text.trim().is_empty() {
        return false;
    }
    let part_end = line
        .parts
        .iter()
        .map(|p| p.start.saturating_add(p.dur.max(0)))
        .max()
        .filter(|&end| end > line.start);
    let end = if line.dur > 0 {
        Some(line.end())
    } else {
        part_end
    };
    match end {
        Some(end) => t_ms <= end.saturating_add(1_200),
        None => lyrics.lines.get(idx + 1).is_some() || t_ms <= line.start.saturating_add(8_000),
    }
}

/// The lyrics with each line's romanization sung in its place: its own timing when it
/// has one, else its words spread over the line's time (a line sung word by word) or
/// swept across the line.
fn romanized(
    lyrics: &crate::lyrics::Lyrics,
    roman: &[Option<super::karaoke::Roman<'_>>],
) -> crate::lyrics::Lyrics {
    let mut out = lyrics.clone();
    for (line, r) in out.lines.iter_mut().zip(roman) {
        match r {
            Some(super::karaoke::Roman::Timed(parts, text)) => {
                (line.text, line.parts) = ((*text).to_owned(), parts.to_vec())
            }
            // A blank romanization keeps the lyric it would replace.
            Some(super::karaoke::Roman::Text(text)) if !text.trim().is_empty() => {
                // Word by word, a romanization that wraps rolls the pill on to its next
                // row only once the first is sung.
                let parts = if line.parts.is_empty() {
                    Vec::new()
                } else {
                    spread(text, line.start, line.dur)
                };
                (line.text, line.parts) = ((*text).to_owned(), parts);
            }
            Some(super::karaoke::Roman::Text(_)) | None => {}
        }
    }
    out
}

/// `text`'s words as parts sharing `dur` from `start` by their length. Spaces take no
/// time: they go with the word before them (or, at the start, the first word).
fn spread(text: &str, start: i32, dur: i32) -> Vec<crate::lyrics::Part> {
    let mut words: Vec<String> = Vec::new();
    for w in text.split_inclusive(char::is_whitespace) {
        match words.last_mut() {
            Some(last) if w.trim().is_empty() || last.trim().is_empty() => last.push_str(w),
            _ => words.push(w.to_owned()),
        }
    }
    let weight = |w: &str| w.trim().chars().count() as i64;
    let total: i64 = words.iter().map(|w| weight(w)).sum();
    let at = |done: i64| start + (dur.max(0) as i64 * done / total.max(1)) as i32;
    let mut done = 0;
    words
        .into_iter()
        .map(|w| {
            let from = at(done);
            done += weight(&w);
            crate::lyrics::Part {
                start: from,
                dur: at(done) - from,
                text: w,
                bg: false,
            }
        })
        .collect()
}

/// The card's lyrics: original lyrics (plus optional romanization/translation and instrumental
/// breaks) drawn inside the deepened sunken glass panel.
fn card_lyrics(app: &mut App, ui: &mut Ui, area: Rect, open: f32, now: f64) -> bool {
    let Some((id, set)) = app.lyrics.as_ref() else {
        app.mini.lyric_h = 0.0;
        return false;
    };
    let Some(lyrics) = app.lyric_prefs.choose(id, set).and_then(|p| set.get(p)) else {
        app.mini.lyric_h = 0.0;
        return false;
    };
    if lyrics.sync == crate::lyrics::Sync::None {
        app.mini.lyric_h = 0.0;
        return false;
    }
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        id.hash(&mut h);
        lyrics.provider.key().hash(&mut h);
        lyrics.unison.hash(&mut h);
        app.theme_id.hash(&mut h);
        app.lyric_prefs.look.hash(&mut h);
        app.show_roman.hash(&mut h);
        app.show_trans.hash(&mut h);
        app.lyric_prefs.target.hash(&mut h);
        if let Some((ev, es, et, _)) = app.lyrics_extras.as_ref() {
            ev.hash(&mut h);
            es.hash(&mut h);
            et.hash(&mut h);
        }
        "card-original-v5".hash(&mut h);
        app.lyric_prefs.text_scale.to_bits().hash(&mut h);
        app.lyric_prefs.deco_scale.to_bits().hash(&mut h);
        h.finish()
    };
    if app.mini.lyric_key != key || app.mini.lyric_lines.is_none() {
        app.mini.lyric_key = key;
        app.mini.lyric_view.reset();
        let mut prepared = lyrics.clone();
        if let Some(first_vocal) = prepared
            .lines
            .iter()
            .find(|l| !l.instrumental && !l.text.trim().is_empty())
            && first_vocal.start >= 1_500
            && !prepared.lines.iter().any(|l| l.start <= 500)
        {
            prepared.lines.insert(
                0,
                crate::lyrics::Line {
                    start: 0,
                    dur: first_vocal.start,
                    instrumental: true,
                    ..Default::default()
                },
            );
        }
        app.mini.lyric_lines = Some(prepared);
    }
    let full = app
        .mini
        .lyric_lines
        .as_ref()
        .expect("the lyrics were cached above");
    if full.lines.is_empty() {
        return false;
    }
    let (roman, trans) = super::nowplaying::decorations(
        app.show_roman,
        app.show_trans,
        &app.lyric_prefs.target,
        app.lyrics_extras.as_ref(),
        id,
        full,
    );
    let playing = app.playing();
    let pos = app.audio.status.position_smooth().as_secs_f64()
        - app.audio.status.lyric_latency().as_secs_f64();
    let pos = app
        .lyric_clock
        .tick(pos, playing, now, app.audio.status.speed() as f64);
    let off = app.lyric_prefs.offset(
        id,
        lyrics.provider,
        lyrics.sync == crate::lyrics::Sync::Word,
    );
    let t = pos - off;
    let t = credit_due(app, lyrics, t, off).map_or(t, |end| t.max(end + 0.05));
    let target_h = if app.mini.lyric_h > 0.0 {
        (app.mini.lyric_h + 12.0).min(area.height())
    } else {
        196.0_f32.min(area.height())
    };
    let one_h =
        ui.ctx()
            .animate_value_with_time(egui::Id::unique(("mini-lyric-band", key)), target_h, 0.2);
    let band_h = egui::lerp(one_h..=area.height(), open.clamp(0.0, 1.0));
    let band = Rect::from_center_size(area.center(), vec2(area.width(), band_h));
    let mut line_ui = ui.new_child(egui::UiBuilder::new().max_rect(area));
    line_ui.set_clip_rect(band.intersect(area));
    let frame = super::karaoke::Frame {
        lyrics: full,
        key,
        roman,
        trans,
        t,
        playing,
        now,
        rect: area,
        style: app.lyric_prefs.style(app.look()),
        accent: app.accent_color(),
        centered: true,
        own: super::karaoke::Own {
            scale: app.lyric_prefs.text_scale.clamp(0.85, 1.25),
            weight: Some(
                app.lyric_prefs
                    .weight
                    .unwrap_or(crate::preset::Weight::Bold),
            ),
            deco_scale: app.lyric_prefs.deco_scale.max(1.12),
            size: Some(24.0),
            anchor: Some(0.5),
            padding: Some(11.0),
            ink: None,
            follow: true,
            active_row: false,
        },
        fullscreen: false,
        glass_chip: app.look().app.glass.instrumental,
        quick_scroll: app.quick_lyric_scroll,
        soft: true,
        copy_menu: false,
    };
    let mut view = std::mem::take(&mut app.mini.lyric_view);
    let out = view.show(&mut line_ui, frame);
    app.mini.lyric_view = view;
    if out.active_h > 0.0 {
        app.mini.lyric_h = out.active_h;
    }
    if let Some(s) = out.seek {
        let at = s
            + app
                .lyric_prefs
                .offset(id, full.provider, full.sync == crate::lyrics::Sync::Word)
            + app.audio.status.lyric_latency().as_secs_f64();
        app.mini.lyric_view.resume();
        app.actions.push(Action::Seek(at.max(0.0) as f32));
    }
    if out.animating {
        super::pace::repaint_after(ui.ctx(), Duration::from_millis(16));
    }
    true
}

/// DynamicRust-inspired Liquid Glass card body (`444 × 346 px`, radius `26`) with balanced
/// controls: 60×60 cover + Title/Artist/Album + 3 glass top buttons, deepened sunken glass lyrics
/// stage (`174 px`), straight seek bar, and bottom transport flanked by Lock/Pin left of Prev.
fn liquid_card_body(app: &mut App, ui: &mut Ui, cr: Rect, now: f64) {
    let ctx = ui.ctx().clone();
    let (l, rt, top) = (cr.left() + 16.0, cr.right() - 16.0, cr.top());
    let track = app.current().cloned();
    let enabled = track.is_some();
    let accent = track_tint(app).unwrap_or_else(|| app.accent_color());

    // Top-right 3 glass circular buttons (`26×26 px`, `step = 29.0`): Full window, Settings/Menu, Close (X).
    let btn_y = top + 25.0;
    let btn_d = 26.0;
    let step = 29.0;
    let close_c = pos2(rt - 13.0, btn_y);
    let menu_c = pos2(close_c.x - step, btn_y);
    let full_c = pos2(menu_c.x - step, btn_y);

    let full_name = crate::tr!(
        "player-with-shortcut",
        action = crate::tr!("player-full-window"),
        key = "Ctrl+M"
    );
    let full_resp = glass_circle_btn(
        ui,
        full_c,
        btn_d,
        false,
        false,
        accent,
        ui.scope_id().with("lg-full"),
        &full_name,
    )
    .on_hover_text(&full_name);
    icon_at(ui, full_c, icon::MAXIMIZE_2, 12.0, theme::text());
    if full_resp.clicked() {
        app.actions.push(Action::Mini(false));
    }

    match &track {
        Some(t) => card_menu(app, ui, menu_c, t, true),
        None => {
            app.mini.menu_button = None;
            let opt_resp = glass_circle_btn(
                ui,
                menu_c,
                btn_d,
                false,
                false,
                accent,
                ui.scope_id().with("lg-settings"),
                crate::tr!("settings-title"),
            );
            icon_at(ui, menu_c, icon::SETTINGS, 12.5, theme::text());
            if opt_resp.clicked() {
                app.actions.push(Action::Mini(false));
                app.actions.push(Action::Go(super::Page::Settings));
            }
        }
    }

    let close_red = Color32::from_rgb(248, 113, 113);
    let close_resp = glass_circle_btn(
        ui,
        close_c,
        btn_d,
        false,
        false,
        close_red,
        ui.scope_id().with("lg-close"),
        crate::tr!("ui-close"),
    )
    .on_hover_text(crate::tr!("ui-close"));
    if close_resp.hovered() {
        ui.painter()
            .circle_filled(close_c, btn_d * 0.5, theme::with_alpha(close_red, 0.28));
    }
    icon_at(
        ui,
        close_c,
        icon::X,
        12.5,
        if close_resp.hovered() {
            Color32::WHITE
        } else {
            theme::text()
        },
    );
    if close_resp.clicked() {
        close_window(app, &ctx);
    }

    // Cover art (`60×60`, `r = 14`), clickable to open Now Playing, wheel for volume.
    let art = Rect::from_min_size(pos2(l, top + 14.0), Vec2::splat(60.0));
    match &track {
        Some(t) => paint_cover(ui, art, &t.thumbs, 14.0, 1.0),
        None => {
            ui.painter()
                .rect_filled(art, 14.0, theme::glass_panel(0.10));
            icon_at(ui, art.center(), icon::MUSIC, 24.0, theme::text_faint());
        }
    }
    app.volume_wheel.cover(ui, art, false);
    let art_border = if enabled {
        let open_tip = if crate::i18n::current().starts_with("vi") {
            "Mở màn hình Đang phát"
        } else {
            "Open Now Playing"
        };
        let art_hit = named(
            ui.interact(art, ui.scope_id().with("lg-art"), Sense::click()),
            open_tip,
        )
        .on_hover_text(open_tip)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
        let hovered = art_hit.hovered();
        if art_hit.clicked() {
            app.actions.push(Action::Mini(false));
            app.actions.push(Action::OpenNowPlaying(true));
        }
        hovered
    } else {
        false
    };
    ui.painter().rect_stroke(
        art,
        14.0,
        egui::Stroke::new(
            if art_border { 1.5 } else { 1.0 },
            if art_border {
                accent.gamma_multiply(0.85)
            } else {
                rgba_f32(1.0, 1.0, 1.0, 0.28)
            },
        ),
        egui::StrokeKind::Inside,
    );

    // Song Title + Artist + Album (no "YouRust" badge or "Bài hát" prefix).
    let info_x = art.right() + 13.0;
    let info_w = (full_c.x - btn_d * 0.5 - 10.0 - info_x).max(40.0);
    let full_w = (rt - info_x).max(40.0);
    match &track {
        Some(t) => {
            let artist_str = t.artist_line();
            let album_str = t
                .album
                .as_ref()
                .map(|a| a.name.trim())
                .filter(|s| !s.is_empty());
            let title_y = match (!artist_str.is_empty(), album_str.is_some()) {
                (true, true) => top + 16.0,
                (true, false) | (false, true) => top + 22.0,
                (false, false) => top + 34.0,
            };
            let tr = widgets::title_at(
                ui,
                pos2(info_x, title_y),
                &t.title,
                t.explicit,
                theme::semibold(15.0),
                theme::text(),
                info_w,
            );
            named(
                ui.interact(tr, ui.scope_id().with("lg-title"), Sense::hover()),
                &widgets::song_name(&t.title, t.explicit),
            )
            .on_hover_text(&t.title);
            if !artist_str.is_empty() {
                let artist_y = if album_str.is_some() {
                    top + 36.0
                } else {
                    top + 44.0
                };
                text_at(
                    ui,
                    pos2(info_x, artist_y),
                    &artist_str,
                    theme::regular(12.5),
                    theme::text_dim(),
                    info_w,
                );
            }
            if let Some(alb) = album_str {
                let (album_y, album_w) = if !artist_str.is_empty() {
                    (top + 54.0, full_w)
                } else {
                    (top + 44.0, info_w)
                };
                text_at(
                    ui,
                    pos2(info_x, album_y),
                    alb,
                    theme::regular(11.5),
                    theme::text_faint(),
                    album_w,
                );
            }
        }
        None => {
            text_at(
                ui,
                pos2(info_x, top + 34.0),
                crate::tr!("player-nothing-playing"),
                theme::semibold(15.0),
                theme::text_dim(),
                info_w,
            );
        }
    }

    // Deepened sunken Liquid Glass lyrics stage (`y = 82..358`, `h = 276`, `r = 15`).
    let panel = Rect::from_min_max(pos2(l, top + 82.0), pos2(rt, top + 358.0));
    paint_liquid_glass_panel(ui, panel, 15.0, accent);

    let lyrics_area = panel.shrink2(vec2(14.0, 10.0));
    let lyrics_shown = enabled && card_lyrics(app, ui, lyrics_area, 1.0, now);
    if !lyrics_shown {
        let label = match &track {
            Some(t) => format!("\u{266A}  {}", widgets::song_name(&t.title, t.explicit)),
            None => crate::tr!("player-nothing-playing").to_owned(),
        };
        let g = widgets::galley(
            ui,
            &label,
            theme::semibold(17.5),
            theme::text(),
            lyrics_area.width(),
        );
        ui.painter()
            .galley(lyrics_area.center() - g.size() / 2.0, g, theme::text());
    }

    // Straight crisp seek bar (`y = 367..387`).
    liquid_seek(
        app,
        ui,
        Rect::from_min_max(pos2(l, top + 367.0), pos2(rt, top + 387.0)),
        track.as_ref(),
        accent,
    );

    // Balanced bottom controls row (`ctrl_y = top + 414.0`):
    // Left: Like/Heart glass button + 4-bar live EQ
    // Left of Back: Lock & Pin glass buttons
    // Center: Prev · Prominent Play/Pause · Next
    // Right: Mute glass button + Volume slider + % readout
    let ctrl_y = top + 414.0;
    let playing = app.playing();

    if let Some(t) = &track {
        let heard = app.playing_track().cloned().unwrap_or_else(|| t.clone());
        let liked = app.heard_liked();
        let like_c = pos2(l + 14.0, ctrl_y);
        let name = if liked {
            crate::tr!("ui-unlike")
        } else {
            crate::tr!("ui-like")
        };
        let lresp = glass_circle_btn(
            ui,
            like_c,
            28.0,
            liked,
            false,
            theme::RED,
            ui.scope_id().with(("lg-like", &heard.id, app.generation)),
            name,
        );
        let gesture = super::ratings::like_gesture(ui, &lresp, (), liked, None);
        let pop = theme::anim_bool(&ctx, ("lg-liked", &heard.id), liked, 0.3);
        let outline = theme::lerp_color(theme::text(), theme::RED, pop);
        super::ratings::unlike_heart(
            ui,
            like_c,
            13.5 * (1.0 + 0.2 * (pop * std::f32::consts::PI).sin()),
            pop,
            outline,
            theme::RED,
            gesture.progress,
        );
        if gesture.hint {
            super::ratings::unlike_hint(ui, &lresp);
        }
        if gesture.activate
            && let Some(action) = app.heard_like_action(!liked)
        {
            app.actions.push(action);
        }
        let eq_rect = Rect::from_center_size(pos2(l + 44.0, ctrl_y), vec2(15.0, 14.0));
        draw_live_eq(ui, eq_rect, now, playing, accent);
    } else {
        let eq_rect = Rect::from_center_size(pos2(l + 12.0, ctrl_y), vec2(15.0, 14.0));
        draw_live_eq(ui, eq_rect, now, false, accent);
    }

    // Lock + Pin buttons positioned to the left of Prev/Back, plus center transport cluster.
    let cx = cr.center().x;
    let prev_c = pos2(cx - 36.0, ctrl_y);
    let play_c = pos2(cx, ctrl_y);
    let next_c = pos2(cx + 36.0, ctrl_y);
    let pin_c = pos2(prev_c.x - 32.0, ctrl_y);
    let lock_c = pos2(pin_c.x - 30.0, ctrl_y);
    let util_d = 26.0;

    let locked = app.mini.card_locked;
    let lock_tip = if crate::i18n::current().starts_with("vi") {
        if locked {
            "Bỏ khóa thẻ (rời chuột tự thu gọn)"
        } else {
            "Khóa thẻ (không tự thu gọn khi rời chuột)"
        }
    } else if locked {
        "Unlock card (collapse when mouse leaves)"
    } else {
        "Lock card open (keep expanded)"
    };
    let lock_resp = glass_circle_btn(
        ui,
        lock_c,
        util_d,
        locked,
        false,
        accent,
        ui.scope_id().with("lg-lock"),
        lock_tip,
    )
    .on_hover_text(lock_tip);
    super::vector::lucide(
        ui,
        if locked { LOCK_PATH } else { LOCK_OPEN_PATH },
        lock_c,
        12.5,
        if locked {
            Color32::WHITE
        } else {
            theme::text()
        },
    );
    if lock_resp.clicked() {
        app.mini.card_locked = !locked;
    }

    let pinned = app.mini.pinned;
    let pin_resp = glass_circle_btn(
        ui,
        pin_c,
        util_d,
        pinned,
        false,
        accent,
        ui.scope_id().with("lg-pin"),
        if pinned {
            crate::tr!("ui-unpin-window")
        } else {
            crate::tr!("settings-keep-on-top")
        },
    );
    icon_at(
        ui,
        pin_c,
        if pinned { icon::PIN } else { icon::PIN_OFF },
        12.5,
        if pinned {
            Color32::WHITE
        } else {
            theme::text()
        },
    );
    if pin_resp.clicked() {
        app.mini.set_pinned(&ctx, !pinned);
    }

    if glass_circle_btn(
        ui,
        prev_c,
        30.0,
        false,
        false,
        accent,
        ui.scope_id().with("lg-prev"),
        crate::tr!("ui-previous"),
    )
    .clicked()
        && enabled
    {
        app.prev();
    }
    icon_at(ui, prev_c, icon::SKIP_BACK, 15.0, theme::text());

    let play_resp = glass_circle_btn(
        ui,
        play_c,
        36.0,
        false,
        true,
        accent,
        ui.scope_id().with("lg-play"),
        if playing {
            crate::tr!("ui-pause")
        } else {
            crate::tr!("ui-play")
        },
    );
    play_glyph(app, ui, play_c, 1.0, theme::text(), now);
    if play_resp.clicked() && enabled {
        app.toggle();
    }

    if glass_circle_btn(
        ui,
        next_c,
        30.0,
        false,
        false,
        accent,
        ui.scope_id().with("lg-next"),
        crate::tr!("ui-next"),
    )
    .clicked()
        && enabled
    {
        app.next();
    }
    icon_at(ui, next_c, icon::SKIP_FORWARD, 15.0, theme::text());

    // Right side: Mute glass button + Volume slider + %.
    let vol = app.audio.volume().clamp(0.0, 1.0);
    let vglyph = if vol == 0.0 {
        icon::VOLUME_X
    } else if vol < 0.5 {
        icon::VOLUME_1
    } else {
        icon::VOLUME_2
    };
    let mute_c = pos2(rt - 108.0, ctrl_y);
    let mute_resp = glass_circle_btn(
        ui,
        mute_c,
        28.0,
        vol == 0.0,
        false,
        Color32::from_rgb(248, 113, 113),
        ui.scope_id().with("lg-mute"),
        if vol == 0.0 {
            crate::tr!("ui-unmute")
        } else {
            crate::tr!("ui-mute")
        },
    );
    icon_at(ui, mute_c, vglyph, 14.0, theme::text());
    if mute_resp.clicked() {
        toggle_mute(app, ui);
    }

    liquid_volume(
        app,
        ui,
        Rect::from_min_max(
            pos2(rt - 90.0, ctrl_y - 10.0),
            pos2(rt - 30.0, ctrl_y + 10.0),
        ),
        accent,
    );
    let pct_lbl = format!("{}%", (vol * 100.0).round() as u32);
    widgets::time_at(
        ui,
        pos2(rt, ctrl_y),
        egui::Align2::RIGHT_CENTER,
        &pct_lbl,
        theme::regular(10.0),
        theme::text_dim(),
    );
}

fn liquid_seek(
    app: &mut App,
    ui: &mut Ui,
    row: Rect,
    track: Option<&crate::model::Track>,
    accent: Color32,
) {
    let total = song_length(app, track);
    let pos = app
        .seek_drag
        .unwrap_or(app.audio.status.position_smooth().as_secs_f32())
        .min(total.max(0.0));
    let font = theme::regular(11.0);
    widgets::time_at(
        ui,
        pos2(row.left(), row.center().y),
        egui::Align2::LEFT_CENTER,
        &fmt_time(pos as u32),
        font.clone(),
        theme::text_dim(),
    );
    let right_g = widgets::time_galley(
        ui,
        &super::fmt_end(pos, total, app.time_left),
        font.clone(),
        theme::text_dim(),
    );
    let right_pos = pos2(
        row.right() - right_g.size().x,
        row.center().y - right_g.size().y / 2.0,
    );
    let right_rect = Rect::from_min_size(right_pos, right_g.size());
    if total > 0.0 {
        let max_w = widgets::time_galley(
            ui,
            &super::fmt_end(0.0, total, true),
            font,
            theme::text_dim(),
        )
        .size()
        .x;
        let hit = Rect::from_min_max(
            pos2(row.right() - max_w, row.top()),
            pos2(row.right(), row.bottom()),
        );
        widgets::time_toggle(
            ui,
            hit,
            right_rect.min,
            right_g,
            [theme::text_dim(), theme::text()],
            &mut app.time_left,
        );
    } else {
        ui.painter()
            .galley(right_rect.min, right_g, theme::text_dim());
    }

    let line = Rect::from_min_max(
        pos2(row.left() + 38.0, row.top()),
        pos2(row.right() - 40.0, row.bottom()),
    );
    let resp = ui.interact(line, ui.scope_id().with("lg-seek"), Sense::click_and_drag());
    let resp = if total > 0.0 {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    };
    resp.widget_info(|| egui::WidgetInfo::slider(total > 0.0, pos as f64, crate::tr!("ui-seek")));
    app.seek_wheel.hover(&resp);
    let h = theme::anim_bool(
        ui.ctx(),
        "lg-seek-h",
        total > 0.0 && (resp.hovered() || resp.dragged()),
        0.14,
    );
    let thick = 3.5 + 1.2 * h;
    let bar = Rect::from_center_size(line.center(), vec2(line.width(), thick));
    ui.painter()
        .rect_filled(bar, thick * 0.5, theme::glass(0.24));
    let frac = if total > 0.0 {
        (pos / total).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let split_x = bar.left() + bar.width() * frac;
    let cy = bar.center().y;
    if split_x > bar.left() + 0.5 {
        let fill = Rect::from_min_size(bar.min, vec2(split_x - bar.left(), thick));
        ui.painter().rect_filled(fill, thick * 0.5, accent);
    }

    super::ab_loop::paint_loop(app, ui, bar, total, pos, thick * 0.5, theme::text());
    super::ab_loop::loop_menu(app, ui, &resp, bar, total, pos);
    let knob_r = 5.0 + 1.2 * h;
    ui.painter().circle_filled(
        pos2(split_x, cy),
        knob_r + 2.0,
        theme::with_alpha(accent, 0.28),
    );
    ui.painter()
        .circle_filled(pos2(split_x, cy), knob_r, Color32::WHITE);

    let at = |p: Pos2| ((p.x - bar.left()) / bar.width().max(1.0)).clamp(0.0, 1.0) * total;
    if total > 0.0
        && let Some(p) = resp.interact_pointer_pos()
    {
        if resp.dragged_by(egui::PointerButton::Primary) {
            app.seek_drag = Some(at(p));
        }
        if resp.drag_stopped_by(egui::PointerButton::Primary) || resp.clicked() {
            app.seek_drag = None;
            app.actions.push(Action::Seek(at(p)));
        }
    }
}

fn liquid_volume(app: &mut App, ui: &mut Ui, area: Rect, accent: Color32) {
    let resp = ui
        .interact(area, ui.scope_id().with("lg-vol"), Sense::click_and_drag())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let h = theme::anim_bool(ui.ctx(), "lg-vol-h", resp.hovered() || resp.dragged(), 0.14);
    let thick = 4.0 + 1.2 * h;
    let bar = Rect::from_center_size(area.center(), vec2(area.width(), thick));
    let mut vol = app.audio.volume().clamp(0.0, 1.0);
    if let Some(p) = resp.interact_pointer_pos()
        && (resp.dragged_by(egui::PointerButton::Primary) || resp.clicked())
    {
        vol = ((p.x - bar.left()) / bar.width().max(1.0)).clamp(0.0, 1.0);
        app.audio.set_volume(vol);
    }
    let scroll = if resp.hovered() {
        super::autoscroll::wheel_y(ui)
    } else {
        0.0
    };
    if scroll != 0.0 {
        vol = (vol + scroll * app.volume_per_px()).clamp(0.0, 1.0);
        app.audio.set_volume(vol);
    }
    ui.painter()
        .rect_filled(bar, thick / 2.0, theme::glass(0.24));
    let fill = Rect::from_min_size(bar.min, vec2(bar.width() * vol, thick));
    ui.painter().rect_filled(fill, thick / 2.0, accent);
    ui.painter().circle_filled(
        pos2(fill.right(), bar.center().y),
        5.5 + 1.2 * h,
        Color32::WHITE,
    );
    resp.widget_info(|| {
        egui::WidgetInfo::slider(true, vol as f64 * 100.0, crate::tr!("ui-volume"))
    });
}

/// The card's menu, narrow enough to sit inside the card with room on both sides.
const MENU_W: f32 = 232.0;

fn menu_open(app: &App, ctx: &egui::Context) -> bool {
    app.mini
        .menu_button
        .is_some_and(|id| egui::Popup::is_id_open(ctx, id.with("popup")))
}

/// The card's ⋮, beside the lyrics button: only while the card is pointed at (`shown`),
/// like the lyrics' bars, or while it has the keyboard's focus. Its menu is what's heard,
/// kept short for the small window: the first actions as icons, then the album and
/// artist, which open in the full window. Add to playlist lists the playlists in it.
fn card_menu(app: &mut App, ui: &mut Ui, c: Pos2, t: &crate::model::Track, _shown: bool) {
    let ctx = ui.ctx().clone();
    let cyan = track_tint(app).unwrap_or_else(|| app.accent_color());
    let resp = glass_circle_btn(
        ui,
        c,
        26.0,
        menu_open(app, &ctx),
        false,
        cyan,
        ui.scope_id().with("lg-menu"),
        crate::tr!("ui-options"),
    );
    icon_at(ui, c, icon::SETTINGS, 12.5, theme::text());
    app.mini.menu_button = Some(resp.id);
    if !menu_open(app, &ctx) {
        app.mini.picking = None;
    }
    let t = app.playing_track().cloned().unwrap_or_else(|| t.clone());
    let mut pick = None;
    widgets::menu_popup(&resp)
        .align(egui::RectAlign::BOTTOM)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            widgets::menu_body(ui, MENU_W);
            if let Some((song, query)) = app.mini.picking.take() {
                app.mini.picking = pick_playlist(app, ui, &song, query).map(|q| (song, q));
                return;
            }
            let asked = app.actions.len();
            super::nowplaying::heard_action_icons(app, ui, &t);
            if app.logged_in
                && let Some(i) = app.actions[asked..]
                    .iter()
                    .position(|a| matches!(a, Action::AddToPlaylist(_)))
            {
                app.actions.remove(asked + i);
                pick = Some(t.clone());
            }
            widgets::menu_divider(ui);
            if widgets::menu_action(ui, Some(icon::MIC_VOCAL), crate::tr!("settings-lyrics")) {
                app.mini.lyrics = !app.mini.lyrics;
            }
            if widgets::menu_action(ui, Some(icon::SETTINGS), crate::tr!("settings-title")) {
                app.actions.push(Action::Mini(false));
                app.actions.push(Action::Go(super::Page::Settings));
            }
            let album = t.album.as_ref().and_then(|a| a.id.clone());
            let artist = t.first_artist_id().map(str::to_owned);
            if let Some(id) = album
                && widgets::menu_action(ui, Some(icon::DISC_3), crate::tr!("player-go-to-album"))
            {
                app.actions.push(Action::Mini(false));
                app.actions
                    .push(Action::Open(crate::model::Target::Album(id)));
            }
            if let Some(id) = artist
                && widgets::menu_action(ui, Some(icon::USER), crate::tr!("player-go-to-artist"))
            {
                app.actions.push(Action::Mini(false));
                app.actions
                    .push(Action::Open(crate::model::Target::Artist(id)));
            }
        });
    if let Some(song) = pick {
        app.mini.picking = Some((song, String::new()));
        egui::Popup::open_id(&ctx, resp.id.with("popup"));
    }
}

/// The card menu's playlists, searchable, in the room the card has below the ⋮: a click
/// adds the song to one and closes the menu, and the back row goes back to the menu.
/// The query, while it's still listing.
fn pick_playlist(
    app: &mut App,
    ui: &mut Ui,
    t: &crate::model::Track,
    mut query: String,
) -> Option<String> {
    if pick_row(
        ui,
        None,
        Some(icon::CHEVRON_LEFT),
        crate::tr!("ui-add-playlist"),
    ) {
        return None;
    }
    ui.add_space(4.0);
    let changed = super::dialogs::search_field(ui, &mut query, 30.0);
    ui.add_space(4.0);
    let cards = app.playlists_to_add_to(&query);
    if cards.is_empty() {
        ui.add_space(6.0);
        if !query.trim().is_empty() {
            ui.label(
                egui::RichText::new(crate::tr!("nav-no-results"))
                    .font(theme::regular(13.0))
                    .color(theme::text_dim()),
            );
        }
        ui.add_space(6.0);
        return Some(query);
    }
    // Down to the card's foot, less the menu's margin and the card's rounded corners.
    let room = ui.ctx().content_rect().bottom() - ui.cursor().top() - 22.0;
    let mut list = egui::ScrollArea::vertical()
        .max_height(room.max(64.0))
        .auto_shrink([false, true]);
    if changed {
        list = list.vertical_scroll_offset(0.0);
    }
    let mut added = false;
    list.show(ui, |ui| {
        for card in &cards {
            let crate::model::Target::Playlist(id) = &card.target else {
                continue;
            };
            // Keyed by playlist, so a row the list shifts under a press isn't clicked in its place.
            if ui
                .push_id(id, |ui| pick_row(ui, Some(&card.thumbs), None, &card.title))
                .inner
            {
                app.add_to_playlist(
                    id.clone(),
                    std::slice::from_ref(t),
                    crate::ytm::Duplicates::Ask,
                );
                added = true;
            }
        }
    });
    if added {
        ui.close();
        return None;
    }
    Some(query)
}

/// A row of the card's playlist list, the menu's rows' height with a small cover.
fn pick_row(
    ui: &mut Ui,
    thumbs: Option<&[crate::model::Thumb]>,
    glyph: Option<char>,
    label: &str,
) -> bool {
    let m = crate::preset::active().app.menu_look;
    let (rect, resp) = ui.allocate_exact_size(
        vec2(ui.available_width(), m.row_px.max(30.0)),
        Sense::click(),
    );
    let resp = named(resp, label).on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, theme::menu_row_radius(), theme::glass(m.hover));
    }
    let art = Rect::from_center_size(pos2(rect.left() + 19.0, rect.center().y), Vec2::splat(22.0));
    match (thumbs, glyph) {
        (Some(thumbs), _) => paint_cover(ui, art, thumbs, 4.0, 1.0),
        (None, Some(glyph)) => icon_at(
            ui,
            art.center(),
            glyph,
            16.0,
            if resp.hovered() {
                theme::text()
            } else {
                theme::text_dim()
            },
        ),
        _ => {}
    }
    let x = rect.left() + 40.0;
    text_at(
        ui,
        pos2(x, rect.center().y - 9.0),
        label,
        theme::regular(14.0),
        theme::text(),
        rect.right() - x - 8.0,
    );
    resp.clicked()
}

/// A right-click anywhere on the card opens the ⋮'s menu, under the ⋮, where it fits.
/// Not over the seek bar, whose own menu sets a loop.
fn card_right_click(app: &App, ui: &Ui, card: Rect) {
    let Some(id) = app.mini.menu_button.filter(|_| ui.is_enabled()) else {
        return;
    };
    let resp = ui.interact(card, ui.scope_id().with("card-right-click"), Sense::hover());
    let popup = id.with("popup");
    if resp.container_secondary_clicked()
        && (!egui::Popup::is_any_open(ui.ctx()) || egui::Popup::is_id_open(ui.ctx(), popup))
    {
        egui::Popup::open_id(ui.ctx(), popup);
    }
}

/// Mute, keeping the volume to go back to, or go back to it.
pub(super) fn toggle_mute(app: &mut App, ui: &Ui) {
    let vol = app.audio.volume();
    let stash = super::shell::unmute_id();
    if vol > 0.0 {
        ui.data_mut(|d| d.insert_temp(stash, vol));
        app.audio.set_volume(0.0);
    } else {
        app.audio
            .set_volume(ui.data(|d| d.get_temp::<f32>(stash)).unwrap_or(0.6));
    }
}

/// The card's seek bar along `line`, with the time so far and the song's length under it.
fn card_seek(app: &mut App, ui: &mut Ui, line: Rect, track: Option<&crate::model::Track>) {
    let total = song_length(app, track);
    let pos = app
        .seek_drag
        .unwrap_or(app.audio.status.position_smooth().as_secs_f32())
        .min(total.max(0.0));
    let resp = ui.interact(
        line.expand2(vec2(4.0, 9.0)),
        ui.scope_id().with("card-seek"),
        Sense::click_and_drag(),
    );
    let resp = if total > 0.0 {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    };
    resp.widget_info(|| egui::WidgetInfo::slider(total > 0.0, pos as f64, crate::tr!("ui-seek")));
    app.seek_wheel.hover(&resp);
    let h = theme::anim_bool(
        ui.ctx(),
        "card-seek-h",
        total > 0.0 && (resp.hovered() || resp.dragged()),
        0.15,
    );
    let thick = 4.0 + 2.0 * h;
    let bar = Rect::from_center_size(line.center(), vec2(line.width(), thick));
    ui.painter()
        .rect_filled(bar, thick / 2.0, theme::glass(0.18));
    let frac = if total > 0.0 { pos / total } else { 0.0 };
    let fill = Rect::from_min_size(bar.min, vec2(bar.width() * frac, thick));
    ui.painter()
        .rect_filled(fill, thick / 2.0, app.accent_color());
    super::ab_loop::paint_loop(app, ui, bar, total, pos, thick / 2.0, theme::text());
    super::ab_loop::loop_menu(app, ui, &resp, bar, total, pos);
    if h > 0.0 {
        ui.painter()
            .circle_filled(pos2(fill.right(), bar.center().y), 6.0 * h, theme::text());
    }
    let font = theme::regular(11.0);
    widgets::time_at(
        ui,
        pos2(bar.left(), bar.bottom() + 7.0),
        egui::Align2::LEFT_TOP,
        &fmt_time(pos as u32),
        font.clone(),
        theme::text_faint(),
    );
    let g = widgets::time_galley(
        ui,
        &super::fmt_end(pos, total, app.time_left),
        font.clone(),
        theme::text_faint(),
    );
    let r = Rect::from_min_size(pos2(bar.right() - g.size().x, bar.bottom() + 7.0), g.size());
    // With no length yet there's no time left to show: just the 0:00.
    if total > 0.0 {
        // As wide as it gets (all the time left), so a second click doesn't land on the card
        // (a double click there opens the main window).
        let w = widgets::time_galley(
            ui,
            &super::fmt_end(0.0, total, true),
            font,
            theme::text_faint(),
        )
        .size()
        .x;
        // Below the seek line's own hit, so a click just under its end still seeks.
        let hit = Rect::from_min_max(
            pos2(bar.right() - w, r.top().max(resp.rect.bottom())),
            r.max,
        );
        widgets::time_toggle(
            ui,
            hit,
            r.min,
            g,
            [theme::text_faint(), theme::text()],
            &mut app.time_left,
        );
    } else {
        ui.painter().galley(r.min, g, theme::text_faint());
    }
    let at = |p: Pos2| ((p.x - bar.left()) / bar.width()).clamp(0.0, 1.0) * total;
    if total > 0.0
        && let Some(p) = resp.interact_pointer_pos()
    {
        if resp.dragged_by(egui::PointerButton::Primary) {
            app.seek_drag = Some(at(p));
        }
        if resp.drag_stopped_by(egui::PointerButton::Primary) || resp.clicked() {
            app.seek_drag = None;
            app.actions.push(Action::Seek(at(p)));
        }
    }
}

/// Picture in picture: the video filling the window (its cover for a song that plays
/// after it). Pointed at, previous / play / next over it, pin, the full window and close
/// at the top right, and a seek line. Drag to move, double-click for the full window.
pub fn video_pip(app: &mut App, ui: &mut Ui, now: f64) {
    let ctx = ui.ctx().clone();
    let r = ctx.content_rect();
    if titlebar::drag_strip(ui, r, "pip").double_clicked() {
        app.actions.push(Action::Mini(false));
    }
    ui.painter().rect_filled(r, 0.0, Color32::BLACK);
    let track = app.current().cloned();
    let video = app.shown_video().cloned();
    let frame = video
        .as_ref()
        .and_then(|t| super::nowplaying::video_frame(app, &ctx, t));
    // The window takes its shape (see `keep_shape`); a song without a video leaves it be.
    app.mini.video_shape = frame
        .as_ref()
        .map(|tex| tex.size_vec2())
        .filter(|s| s.x > 0.0 && s.y > 0.0)
        .map(|s| s.x / s.y);
    match (&frame, &video, &track) {
        (Some(tex), _, _) => {
            let size = tex.size_vec2();
            let fit = size * (r.width() / size.x).min(r.height() / size.y);
            egui::Image::from_texture((tex.id(), fit))
                .paint_at(ui, Rect::from_center_size(r.center(), fit));
        }
        (None, Some(v), _) => {
            let fit = vec2(16.0, 9.0) * (r.width() / 16.0).min(r.height() / 9.0);
            super::nowplaying::video_placeholder(
                ui,
                Rect::from_center_size(r.center(), fit),
                v,
                0.0,
            );
        }
        (None, None, Some(t)) => paint_cover(
            ui,
            Rect::from_center_size(r.center(), Vec2::splat(r.height() - 24.0)),
            &t.thumbs,
            theme::thumb_radius() + 2.0,
            1.0,
        ),
        (None, None, None) => icon_at(ui, r.center(), icon::MUSIC, 32.0, theme::text_faint()),
    }

    // The controls, while pointed at (or one has the keyboard).
    let keys = ["prev", "play", "next", "pin", "full", "close"];
    let btn_id = |key: &str| egui::Id::unique(("pip-btn", key));
    let focused = ctx
        .memory(|m| m.focused())
        .is_some_and(|f| keys.iter().any(|k| btn_id(k) == f));
    let over = ctx
        .input(|i| i.pointer.hover_pos())
        .is_some_and(|p| r.contains(p));
    let reveal = theme::anim_bool(&ctx, "pip-controls", over || focused, 0.15);
    if reveal <= 0.0 {
        return;
    }
    ui.painter()
        .rect_filled(r, 0.0, Color32::from_black_alpha((110.0 * reveal) as u8));
    let enabled = track.is_some();
    let btn = |ui: &mut Ui, c: Pos2, side: f32, key: &str, name: &str| -> egui::Response {
        let b = Rect::from_center_size(c, Vec2::splat(side));
        let resp = named(ui.interact(b, btn_id(key), Sense::click()), name)
            .on_hover_text(name)
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let h = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.12);
        if h > 0.0 {
            ui.painter().circle_filled(
                c,
                side / 2.0,
                Color32::WHITE.gamma_multiply(0.16 * h * reveal),
            );
        }
        if resp.has_focus() {
            ui.painter()
                .circle_stroke(c, side / 2.0 - 1.0, egui::Stroke::new(1.5, Color32::WHITE));
        }
        resp
    };
    // Not while still fading in: a quick click there was meant for the window.
    let live = |resp: &egui::Response| resp.clicked() && (reveal > 0.5 || resp.has_focus());
    let white = Color32::WHITE.gamma_multiply(reveal);

    // Previous, play, next, in the middle.
    let c = r.center();
    let gap = (r.width() * 0.16).clamp(48.0, 84.0);
    let prev = btn(
        ui,
        c - vec2(gap, 0.0),
        44.0,
        "prev",
        crate::tr!("ui-previous"),
    );
    icon_at(ui, c - vec2(gap, 0.0), icon::SKIP_BACK, 22.0, white);
    if live(&prev) && enabled {
        app.prev();
    }
    let next = btn(ui, c + vec2(gap, 0.0), 44.0, "next", crate::tr!("ui-next"));
    icon_at(ui, c + vec2(gap, 0.0), icon::SKIP_FORWARD, 22.0, white);
    if live(&next) && enabled {
        app.next();
    }
    let play = btn(
        ui,
        c,
        56.0,
        "play",
        if app.playing() {
            crate::tr!("ui-pause")
        } else {
            crate::tr!("ui-play")
        },
    );
    ui.painter().circle_filled(c, 26.0, white);
    play_glyph(app, ui, c, 1.3, Color32::BLACK.gamma_multiply(reveal), now);
    if live(&play) && enabled {
        app.toggle();
    }

    // Top right: close (with no system frame to have one), the full window, pin.
    let mut x = r.right() - 22.0;
    let mut corner = |ui: &mut Ui, glyph: char, key: &str, name: &str| -> bool {
        let resp = btn(ui, pos2(x, r.top() + 22.0), 32.0, key, name);
        icon_at(ui, pos2(x, r.top() + 22.0), glyph, 16.0, white);
        x -= 36.0;
        live(&resp)
    };
    if own_close_button() && corner(ui, icon::X, "close", crate::tr!("ui-close")) {
        close_window(app, &ctx);
    }
    if corner(
        ui,
        icon::MAXIMIZE_2,
        "full",
        &crate::tr!(
            "player-with-shortcut",
            action = crate::tr!("player-full-window"),
            key = "Ctrl+M"
        ),
    ) {
        app.actions.push(Action::Mini(false));
    }
    let pinned = app.mini.pinned;
    if corner(
        ui,
        if pinned { icon::PIN } else { icon::PIN_OFF },
        "pin",
        if pinned {
            crate::tr!("ui-unpin-window")
        } else {
            crate::tr!("settings-keep-on-top")
        },
    ) {
        app.mini.set_pinned(&ctx, !pinned);
    }

    let mut faded = ui.new_child(egui::UiBuilder::new().max_rect(r));
    faded.multiply_opacity(reveal);
    seek_line(app, &mut faded, r, track.as_ref());
}

fn own_close_button() -> bool {
    cfg!(target_os = "macos") || titlebar::custom()
}

/// What the mini player's × does.
fn close_window(app: &mut App, ctx: &egui::Context) {
    match CLOSE {
        CloseButton::LikeFullWindow => ctx.send_viewport_cmd(ViewportCommand::Close),
        CloseButton::Expand => app.actions.push(Action::Mini(false)),
    }
}

/// The song's length in seconds: its stream's, else what it's listed with, else 0.
fn song_length(app: &App, track: Option<&crate::model::Track>) -> f32 {
    app.audio
        .status
        .duration()
        .map(|d| d.as_secs_f32())
        .or(track.and_then(|t| t.duration).map(|d| d as f32))
        .unwrap_or(0.0)
}

/// A line along the bottom; thicker on hover, with the time under the pointer.
fn seek_line(app: &mut App, ui: &mut Ui, r: Rect, track: Option<&crate::model::Track>) {
    let status = app.audio.status.clone();
    let total = song_length(app, track);
    let pos = app
        .seek_drag
        .unwrap_or(status.position_smooth().as_secs_f32())
        .min(total.max(0.0));
    let hit = Rect::from_min_max(pos2(r.left(), r.bottom() - 10.0), r.max);
    let resp = ui.interact(
        hit,
        ui.scope_id().with("mini-seek"),
        Sense::click_and_drag(),
    );
    let resp = if total > 0.0 {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    };
    resp.widget_info(|| egui::WidgetInfo::slider(total > 0.0, pos as f64, crate::tr!("ui-seek")));
    app.seek_wheel.hover(&resp);
    let h = theme::anim_bool(
        ui.ctx(),
        "mini-seek-h",
        total > 0.0 && (resp.hovered() || resp.dragged()),
        0.15,
    );
    let thick = 4.0 + 2.0 * h;
    let line = Rect::from_min_max(pos2(r.left(), r.bottom() - thick), r.max);
    ui.painter().rect_filled(line, 0.0, theme::glass(0.2));
    let frac = if total > 0.0 { pos / total } else { 0.0 };
    ui.painter().rect_filled(
        Rect::from_min_size(line.min, vec2(line.width() * frac, thick)),
        0.0,
        app.accent_color(),
    );
    super::ab_loop::paint_loop(app, ui, line, total, pos, 0.0, theme::text());
    super::ab_loop::loop_menu(app, ui, &resp, line, total, pos);
    let at = |p: Pos2| ((p.x - r.left()) / r.width()).clamp(0.0, 1.0) * total;
    if h > 0.0
        && let Some(p) = resp.hover_pos().or(resp.interact_pointer_pos())
    {
        // With the time left on, what would be left from there.
        let txt = super::fmt_running(at(p), total, app.time_left);
        let g = widgets::time_galley(ui, &txt, theme::semibold(11.5), Color32::WHITE);
        let half = g.size().x / 2.0 + 6.0;
        let x = p.x.clamp(r.left() + half + 2.0, r.right() - half - 2.0);
        let bg = Rect::from_center_size(pos2(x, line.top() - 13.0), g.size() + vec2(12.0, 5.0));
        ui.painter().rect_filled(
            bg,
            theme::menu_radius() as f32,
            theme::shade(0.8).gamma_multiply(h),
        );
        ui.painter()
            .galley(bg.min + vec2(6.0, 2.5), g, Color32::WHITE.gamma_multiply(h));
    }
    if total > 0.0
        && let Some(p) = resp.interact_pointer_pos()
    {
        if resp.dragged_by(egui::PointerButton::Primary) {
            app.seek_drag = Some(at(p));
        }
        if resp.drag_stopped_by(egui::PointerButton::Primary) || resp.clicked() {
            app.seek_drag = None;
            app.actions.push(Action::Seek(at(p)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pill_sings_the_romanization_in_place_of_the_line() {
        use crate::lyrics::{Line, Lyrics, Part, Provider, Sync};
        let part = |start, text: &str| Part {
            start,
            dur: 400,
            text: text.to_owned(),
            bg: false,
        };
        let lines = vec![
            // Shipped with its own timing.
            Line {
                start: 0,
                dur: 800,
                text: "君に".into(),
                parts: vec![part(0, "君"), part(400, "に")],
                romanization: Some("kimi ni".into()),
                timed_roman: vec![part(0, "kimi "), part(400, "ni")],
                ..Default::default()
            },
            // Only the translation service's, untimed.
            Line {
                start: 1000,
                dur: 800,
                text: "会いたい".into(),
                parts: vec![part(1000, "会い"), part(1400, "たい")],
                ..Default::default()
            },
            Line {
                start: 2000,
                dur: 800,
                text: "hello".into(),
                parts: vec![part(2000, "hello")],
                ..Default::default()
            },
        ];
        let lyrics = Lyrics {
            lines,
            sync: Sync::Word,
            provider: Provider::BLyricsRich,
            language: None,
            songwriters: vec![],
            unison: None,
        };
        let extras = crate::translate::Extras {
            roman: vec![None, Some("ai tai".into()), Some("hello".into())],
            trans: vec![],
        };
        let extras = (
            "v".to_owned(),
            Provider::BLyricsRich.key().to_owned(),
            "en".to_owned(),
            extras,
        );
        let (roman, _) =
            super::super::nowplaying::decorations(true, false, "en", Some(&extras), "v", &lyrics);
        let out = romanized(&lyrics, &roman);
        assert_eq!(out.lines[0].text, "kimi ni");
        assert_eq!(out.lines[0].parts, lyrics.lines[0].timed_roman);
        assert_eq!(out.lines[1].text, "ai tai");
        // An untimed romanization's words share the line's time by their length.
        let spread = |start, dur, text: &str| Part {
            start,
            dur,
            text: text.to_owned(),
            bg: false,
        };
        assert_eq!(
            out.lines[1].parts,
            vec![spread(1000, 320, "ai "), spread(1320, 480, "tai")]
        );
        assert_eq!(out.lines[2], lyrics.lines[2]);
        // Switched off, the pill sings the lyrics as they are.
        let (roman, _) =
            super::super::nowplaying::decorations(false, false, "en", Some(&extras), "v", &lyrics);
        assert_eq!(romanized(&lyrics, &roman).lines, lyrics.lines);
    }

    #[test]
    fn spread_romanization_spaces_take_no_singing_time() {
        let part = |start, dur, text: &str| crate::lyrics::Part {
            start,
            dur,
            text: text.to_owned(),
            bg: false,
        };
        assert_eq!(
            spread(" ai  tai", 0, 500),
            vec![part(0, 200, " ai  "), part(200, 300, "tai")]
        );
    }

    #[test]
    fn picture_in_picture_takes_the_videos_shape_within_its_limits() {
        let wide = 16.0 / 9.0;
        // A 4:3 video in the first 16:9 window: the width stays.
        assert_eq!(
            in_shape(4.0 / 3.0, vec2(480.0, 270.0), false, VIDEO_MIN, VIDEO_MAX),
            vec2(480.0, 360.0)
        );
        // Made taller: the height stays.
        assert_eq!(
            in_shape(wide, vec2(480.0, 360.0), true, VIDEO_MIN, VIDEO_MAX),
            vec2(640.0, 360.0)
        );
        // Never past the limits, in either direction, and still the video's shape.
        assert_eq!(
            in_shape(wide, vec2(2000.0, 100.0), false, VIDEO_MIN, VIDEO_MAX),
            vec2(1280.0, 720.0)
        );
        assert_eq!(
            in_shape(wide, vec2(100.0, 100.0), false, VIDEO_MIN, VIDEO_MAX),
            vec2(240.0, 135.0)
        );
        // A tall video can't be wider than the tallest window allows.
        let tall = in_shape(9.0 / 16.0, vec2(480.0, 270.0), false, VIDEO_MIN, VIDEO_MAX);
        assert!(tall.y <= VIDEO_MAX.y + 0.01 && (tall.x / tall.y - 9.0 / 16.0).abs() < 0.001);
    }

    #[test]
    fn the_side_a_resize_changed_more_is_the_one_kept() {
        assert!(height_led(vec2(480.0, 270.0), vec2(490.0, 400.0)));
        assert!(!height_led(vec2(480.0, 270.0), vec2(700.0, 280.0)));
        // Both by the same share: the width.
        assert!(!height_led(vec2(400.0, 200.0), vec2(800.0, 400.0)));
    }

    #[test]
    fn first_place_is_the_work_areas_corner() {
        let area = Rect::from_min_max(pos2(0.0, 0.0), pos2(2560.0, 1400.0));
        let p = corner_place(area, Vec2::ZERO, 1.0, 1.0);
        assert_eq!(
            (p.x, p.y, p.w, p.h),
            (2560.0 - 400.0 - 16.0, 1400.0 - 112.0 - 16.0, SIZE.x, SIZE.y)
        );
        // Scaled: pixels grow with the scale, points don't.
        let p = corner_place(area, vec2(0.0, 0.0), 1.5, 1.0);
        assert_eq!(
            (p.x, p.y, p.w),
            (2560.0 - 600.0 - 24.0, 1400.0 - 168.0 - 24.0, SIZE.x)
        );
        // A second monitor left of the main one has negative coordinates.
        let left = Rect::from_min_max(pos2(-1920.0, 100.0), pos2(0.0, 1140.0));
        let p = corner_place(left, vec2(2.0, 2.0), 1.0, 1.0);
        assert_eq!((p.x, p.y), (-402.0 - 16.0, 1140.0 - 114.0 - 16.0));
        // Never past the area's top left, however small it is.
        let tiny = Rect::from_min_max(pos2(10.0, 20.0), pos2(200.0, 50.0));
        let p = corner_place(tiny, Vec2::ZERO, 1.0, 1.0);
        assert_eq!((p.x, p.y), (10.0, 20.0));
        // Zoomed in, a point is bigger: the strip still ends at the margin.
        let p = corner_place(area, Vec2::ZERO, 1.0, 2.0);
        assert_eq!(
            (p.x, p.y, p.zoom),
            (2560.0 - 800.0 - 16.0, 1400.0 - 224.0 - 16.0, 2.0)
        );
    }

    #[test]
    fn the_pill_keeps_its_screen_edge_through_hover_expansion() {
        let (win, ppp) = (Rect::from_min_size(Pos2::ZERO, PILL_WINDOW), 1.5);
        let shape = |width, alignment| {
            region(
                pill_rect(win, width, false, alignment),
                PILL_HEIGHT / 2.0,
                ppp,
            )
        };
        let open = shape(PILL_OPEN, 0.0);
        assert_eq!(shape(PILL_OPEN, 1.0), open);
        for width in [PILL_REST, (PILL_REST + PILL_OPEN) / 2.0] {
            let left = shape(width, 0.0);
            let right = shape(width, 1.0);
            assert_eq!(left.0, open.0);
            assert!(left.2 < open.2);
            assert_eq!(right.2, open.2);
            assert!(right.0 > open.0);
        }
        assert_eq!(
            open,
            (
                0,
                0,
                (PILL_WINDOW.x * ppp).ceil() as i32,
                (PILL_WINDOW.y * ppp).ceil() as i32,
                60
            )
        );
        // The card fills its window; the pill sits at either end of it.
        let tall = Rect::from_min_size(Pos2::ZERO, CARD_WINDOW);
        let c = region(card_rect(tall), CARD_RADIUS, ppp);
        assert_eq!(
            c,
            (
                0,
                0,
                (CARD_WINDOW.x * ppp).ceil() as i32,
                (CARD_WINDOW.y * ppp).ceil() as i32,
                c.4
            )
        );
        let (top, low) = (
            pill_rect(tall, PILL_OPEN, false, 1.0),
            pill_rect(tall, PILL_OPEN, true, 1.0),
        );
        assert_eq!(low.top() - top.top(), CARD_TRAVEL);
    }

    #[test]
    fn a_lost_full_window_is_centred() {
        let area = Rect::from_min_max(pos2(1920.0, 0.0), pos2(3840.0, 1040.0));
        let p = centered(area, vec2(1200.0, 780.0), Vec2::ZERO, 1.0, 1.0);
        assert_eq!((p.x, p.y, p.w, p.h), (1920.0 + 360.0, 130.0, 1200.0, 780.0));
        // Bigger than the area: its top left stays on it.
        let p = centered(area, vec2(1000.0, 800.0), Vec2::ZERO, 2.0, 1.0);
        assert_eq!((p.x, p.y), (1920.0, 0.0));
    }

    #[test]
    fn a_full_window_below_its_minimum_is_never_kept() {
        let mut m = Mini::load(|_| None);
        m.screens = Screens {
            on_a_monitor: |_| true,
            work_area: || Some(Rect::from_min_max(pos2(0.0, 0.0), pos2(1920.0, 1040.0))),
        };
        let ok = Place {
            x: 10.0,
            y: 20.0,
            w: 900.0,
            h: 600.0,
            scale: 1.0,
            zoom: 1.0,
        };
        assert_eq!(m.full_place(ok, Vec2::ZERO), ok);
        // The strip's size: the default size, centered on the monitor.
        let strip = Place {
            w: SIZE.x,
            h: SIZE.y,
            ..ok
        };
        let area = Rect::from_min_max(pos2(0.0, 0.0), pos2(1920.0, 1040.0));
        assert_eq!(
            m.full_place(strip, Vec2::ZERO),
            centered(area, vec2(1200.0, 780.0), Vec2::ZERO, 1.0, 1.0)
        );
        // A small monitor: what fits, never below the minimum.
        m.screens.work_area = || Some(Rect::from_min_max(pos2(0.0, 0.0), pos2(1000.0, 700.0)));
        let p = m.full_place(strip, Vec2::ZERO);
        assert_eq!((p.w, p.h), (900.0, 630.0));
        m.screens.work_area = || Some(Rect::from_min_max(pos2(0.0, 0.0), pos2(800.0, 500.0)));
        assert_eq!(
            m.full_place(strip, Vec2::ZERO).size(),
            Vec2::from(crate::MIN_SIZE)
        );
        // No monitor to go by: its place, at least the minimum size.
        m.screens.work_area = || None;
        assert_eq!(
            m.full_place(strip, Vec2::ZERO),
            Place {
                w: 760.0,
                h: 480.0,
                ..strip
            }
        );
        // Once repaired, that place is what's saved, maximized or not; a switch takes over.
        assert_eq!(m.full_window(), None);
        m.repaired = Some((ok, true));
        assert_eq!(m.full_window(), Some(ok.eframe_window(true)));
        m.restored_max = Some(strip);
        assert_eq!(m.full_window(), Some(strip.eframe_window(true)));
    }

    #[test]
    fn remembered_sizes_stay_in_limits() {
        let p = Place {
            x: 5.0,
            y: 6.0,
            w: 2000.0,
            h: 300.0,
            scale: 1.25,
            zoom: 1.0,
        };
        assert_eq!(
            clamp_size(p),
            Place {
                w: MAX_W,
                h: SIZE.y,
                ..p
            }
        );
        assert_eq!(clamp_size(Place { w: 10.0, ..p }).w, MIN_W);
    }

    #[test]
    fn a_strip_saved_at_another_zoom_keeps_its_height() {
        // Saved at 100% (with a short height, as one could be), opened at 125%: the same
        // size in points, so it doesn't creep over zoom round trips, and its own height.
        let p = Place {
            x: 0.0,
            y: 0.0,
            w: 500.0,
            h: 89.6,
            scale: 1.0,
            zoom: 1.0,
        };
        assert_eq!(go_size(p, 1.25, true), vec2(500.0, SIZE.y));
        assert_eq!(
            go_size(Place { zoom: 1.25, ..p }, 1.0, true),
            vec2(500.0, SIZE.y)
        );
        // And in its width limits.
        assert_eq!(
            go_size(Place { w: 10.0, ..p }, 1.25, true),
            vec2(MIN_W, SIZE.y)
        );
        // The full window keeps its size in pixels.
        assert_eq!(
            go_size(
                Place {
                    w: 1250.0,
                    h: 1000.0,
                    ..p
                },
                1.25,
                false
            ),
            vec2(1000.0, 800.0)
        );
    }

    #[test]
    fn full_window_is_saved_in_eframes_format() {
        let p = Place {
            x: 814.0,
            y: -183.0,
            w: 1200.0,
            h: 812.0,
            scale: 1.0,
            zoom: 1.0,
        };
        assert_eq!(
            p.eframe_window(false),
            "(normal_geometry:(outer_position_pixels:Some((x:814.0,y:-183.0)),scale_factor:1.0,inner_size_points:(x:1200.0,y:812.0)),fullscreen:false,maximized:false)"
        );
        let s = p.eframe_window(true);
        assert!(s.ends_with("maximized:true)"));
    }

    #[test]
    fn places_round_trip_through_settings() {
        let p = Place {
            x: -1500.0,
            y: 900.0,
            w: 420.0,
            h: SIZE.y,
            scale: 1.5,
            zoom: 1.25,
        };
        let back: Place = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(back, p);
        // Saved before places had a zoom: unzoomed.
        let old: Place =
            serde_json::from_str(r#"{"x":1.0,"y":2.0,"w":400.0,"h":112.0,"scale":1.0}"#).unwrap();
        assert_eq!(old.zoom, 1.0);
        // A full window kept at 100% comes back the same size in pixels at 125%.
        assert_eq!(
            Place {
                w: 1250.0,
                h: 1000.0,
                zoom: 1.0,
                ..p
            }
            .size_at(1.25),
            vec2(1000.0, 800.0)
        );
        let m = Mini::load(|k| (k == "mini_window").then(|| serde_json::to_string(&p).unwrap()));
        assert_eq!(m.place, Some(p));
        assert_eq!(m.pinned, PINNED_BY_DEFAULT);
        let m = Mini::load(|k| (k == "mini_pinned").then(|| "0".to_owned()));
        assert!(!m.pinned && m.place.is_none() && !m.active());
        // The lyrics' auto-hide and cover background are on unless turned off; the
        // background starts slightly blurred and mostly visible.
        let m = Mini::load(|_| None);
        assert!(m.lyrics_autohide && m.cover_bg && !m.pill_extended);
        #[cfg(target_os = "macos")]
        {
            assert!(m.all_spaces);
            assert!(!Mini::load(|k| (k == "mini_all_spaces").then(|| "0".to_owned())).all_spaces);
        }
        // Two-finger scrolling over it changes the volume unless swiping is turned on.
        assert!(!m.swipe_to_corner);
        assert!(
            Mini::load(|k| (k == "mini_swipe_to_corner").then(|| "1".to_owned())).swipe_to_corner
        );
        assert_eq!((m.cover_blur, m.cover_opacity), (6.0, 55.0));
        assert!(!m.card_locked);
        assert!(Mini::load(|k| (k == "mini_card_locked").then(|| "1".to_owned())).card_locked);
        // The pill defaults to translucent Liquid Glass unless adjusted, and stays >= 10%.
        assert_eq!(m.pill_opacity, 82.0);
        assert_eq!(
            Mini::load(|k| (k == "mini_pill_opacity").then(|| "2".to_owned())).pill_opacity,
            10.0
        );
        assert_eq!(
            Mini::load(|k| (k == "mini_pill_opacity").then(|| "NaN".to_owned())).pill_opacity,
            82.0
        );
        let m = Mini::load(|k| {
            (k == "mini_lyrics_autohide" || k == "mini_cover_bg" || k == "mini_pill_extended")
                .then(|| "1".to_owned())
                .or_else(|| match k {
                    "mini_cover_blur" => Some("6".to_owned()),
                    "mini_cover_opacity" => Some("45".to_owned()),
                    "mini_pill_opacity" => Some("60".to_owned()),
                    _ => None,
                })
        });
        assert!(m.lyrics_autohide && m.cover_bg && m.pill_extended);
        assert_eq!(
            (m.cover_blur, m.cover_opacity, m.pill_opacity),
            (6.0, 45.0, 60.0)
        );
    }

    #[test]
    fn a_profile_without_a_saved_style_uses_the_pill() {
        let dir = std::env::temp_dir().join(format!("ytm-rs-pill-default-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(pill_saved(&dir));
        save_pill(&dir, false).unwrap();
        assert!(!pill_saved(&dir));
        save_pill(&dir, true).unwrap();
        assert!(pill_saved(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn liquid_card_auto_collapse_respects_lock_busy_and_grace() {
        assert!(!should_auto_collapse(true, false, false, true, 10.0, 10.0));
        assert!(!should_auto_collapse(false, true, false, true, 10.0, 10.0));
        assert!(!should_auto_collapse(false, false, true, true, 10.0, 10.0));
        assert!(!should_auto_collapse(
            false,
            false,
            false,
            false,
            CARD_ENTER_GRACE - 0.1,
            0.0
        ));
        assert!(should_auto_collapse(
            false,
            false,
            false,
            false,
            CARD_ENTER_GRACE,
            0.0
        ));
        assert!(!should_auto_collapse(
            false,
            false,
            false,
            true,
            5.0,
            CARD_LEAVE_DELAY - 0.02
        ));
        assert!(should_auto_collapse(
            false,
            false,
            false,
            true,
            5.0,
            CARD_LEAVE_DELAY
        ));
    }

    #[test]
    fn liquid_pill_auto_expand_triggers_on_hover_delay_or_click() {
        assert!(should_auto_expand(false, 0.0, true));
        assert!(!should_auto_expand(
            true,
            PILL_HOVER_EXPAND_DELAY - 0.02,
            false
        ));
        assert!(should_auto_expand(true, PILL_HOVER_EXPAND_DELAY, false));
        assert!(!should_auto_expand(false, 2.0, false));
    }

    #[test]
    fn latin_filter_accepts_vietnamese_and_rejects_non_latin_scripts() {
        assert!(!has_non_latin("Là em bối rối, sợ mình nóng vội ♪"));
        assert!(!has_non_latin("Waiting for love (Acoustic)"));
        assert!(has_non_latin("사랑해"));
        assert!(has_non_latin("你好世界"));
        assert!(has_non_latin("こんにちは"));
    }

    #[test]
    fn latin_only_lyrics_transliterates_cjk_korean_and_hides_unromanizable_lines() {
        use crate::lyrics::{Line, Lyrics, Part, Provider, Sync};
        let part = |start, dur, text: &str| Part {
            start,
            dur,
            text: text.to_owned(),
            bg: false,
        };
        let lines = vec![
            Line {
                start: 0,
                dur: 1500,
                text: "Là em bối rối".into(),
                parts: vec![part(0, 1500, "Là em bối rối")],
                ..Default::default()
            },
            Line {
                start: 2000,
                dur: 1500,
                text: "사랑해".into(),
                ..Default::default()
            },
            Line {
                start: 4000,
                dur: 1500,
                text: "你好世界".into(),
                ..Default::default()
            },
            Line {
                start: 6000,
                dur: 1500,
                text: "こんにちは".into(),
                ..Default::default()
            },
            Line {
                start: 8000,
                dur: 1500,
                text: "ありがとう".into(),
                ..Default::default()
            },
            Line {
                start: 10000,
                dur: 1500,
                text: "★☆".into(),
                ..Default::default()
            },
        ];
        let lyrics = Lyrics {
            lines,
            sync: Sync::Word,
            provider: Provider::LrclibSynced,
            language: None,
            songwriters: vec![],
            unison: None,
        };
        let roman = vec![
            None,
            None,
            None,
            Some(super::super::karaoke::Roman::Text("konnichiwa")),
            None,
            None,
        ];
        let out = latin_only_lyrics(&lyrics, &roman);
        assert_eq!(out.lines[0].text, "Là em bối rối");
        assert!(!out.lines[0].instrumental);
        assert!(!has_non_latin(&out.lines[1].text) && !out.lines[1].text.is_empty());
        assert!(!out.lines[1].instrumental);
        assert!(!has_non_latin(&out.lines[2].text) && !out.lines[2].text.is_empty());
        assert!(!out.lines[2].instrumental);
        assert_eq!(out.lines[3].text, "konnichiwa");
        assert!(!out.lines[3].instrumental);
        assert_eq!(out.lines[4].text, "arigatou");
        assert!(!out.lines[4].instrumental);
        assert!(out.lines[5].instrumental && out.lines[5].text.is_empty());

        let yue_lyrics = Lyrics {
            lines: vec![Line {
                start: 0,
                dur: 1500,
                text: "你好世界".into(),
                ..Default::default()
            }],
            sync: Sync::Line,
            provider: Provider::LrclibSynced,
            language: Some("yue".into()),
            songwriters: vec![],
            unison: None,
        };
        let yue_out = latin_only_lyrics(&yue_lyrics, &[None]);
        assert!(yue_out.lines[0].instrumental && yue_out.lines[0].text.is_empty());
    }

    #[test]
    fn active_vocal_lyric_falls_back_to_title_during_intro_instrumental_and_outro() {
        use crate::lyrics::{Line, Lyrics, Provider, Sync};
        let lines = vec![
            Line {
                start: 0,
                dur: 5000,
                text: String::new(),
                instrumental: true,
                ..Default::default()
            },
            Line {
                start: 5000,
                dur: 3000,
                text: "First line".into(),
                ..Default::default()
            },
            Line {
                start: 10000,
                dur: 4000,
                text: String::new(),
                instrumental: true,
                ..Default::default()
            },
            Line {
                start: 14000,
                dur: 2500,
                text: "Second line".into(),
                ..Default::default()
            },
        ];
        let lyrics = Lyrics {
            lines,
            sync: Sync::Line,
            provider: Provider::LrclibSynced,
            language: None,
            songwriters: vec![],
            unison: None,
        };
        assert!(!has_active_vocal_lyric(&lyrics, 2000));
        assert!(has_active_vocal_lyric(&lyrics, 6000));
        assert!(has_active_vocal_lyric(&lyrics, 8500));
        assert!(!has_active_vocal_lyric(&lyrics, 9500));
        assert!(!has_active_vocal_lyric(&lyrics, 11000));
        assert!(has_active_vocal_lyric(&lyrics, 15000));
        assert!(!has_active_vocal_lyric(&lyrics, 18000));
    }

    #[test]
    fn spring_converges_smoothly_to_target() {
        let mut pos = 180.0;
        let mut vel = 0.0;
        let mut moving = true;
        for _ in 0..120 {
            moving = step_spring(&mut pos, &mut vel, 360.0, 380.0, 30.0, 1.0 / 120.0);
            if !moving {
                break;
            }
        }
        assert!(!moving);
        assert_eq!(pos, 360.0);
        assert_eq!(vel, 0.0);
    }

    #[test]
    fn dynamic_pill_width_adapts_between_min_and_max() {
        assert_eq!(compute_pill_width(0.0, false), PILL_MIN_W);
        let short_w = compute_pill_width(140.0, false);
        let eq_w = compute_pill_width(140.0, true);
        assert!(short_w > PILL_MIN_W && short_w < PILL_OPEN);
        assert!(eq_w > short_w);
        assert_eq!(compute_pill_width(500.0, false), PILL_OPEN);
    }

    #[test]
    fn single_line_lyric_normalization_strips_newlines_and_extra_spaces() {
        assert_eq!(
            normalize_single_line_lyric("  Là em   bối rối\r\nsợ mình\n  nóng vội  "),
            "Là em bối rối sợ mình nóng vội"
        );
        assert_eq!(normalize_single_line_lyric("\n\t  \r\n"), "");
        assert_eq!(compute_pill_width(0.0, false), PILL_MIN_W);
        assert!(compute_pill_width(240.0, false) > compute_pill_width(120.0, false));
    }

    #[test]
    fn balanced_two_line_split_equalizes_line_widths() {
        let line = crate::lyrics::Line {
            start: 1000,
            dur: 4000,
            text: "Em oi lau dai tinh ai do chang co tren tran gian".into(),
            ..Default::default()
        };
        let words = build_pill_display_words(&line, None);
        let (split, wl, wr) = split_balanced_two_lines(&words, |s| s.len() as f32 * 7.5).unwrap();
        let top = join_word_slice_text(&words[..split]);
        let bottom = join_word_slice_text(&words[split..]);
        assert!(!top.is_empty() && !bottom.is_empty());
        assert!(
            (wl - wr).abs() <= 35.0,
            "unbalanced widths: {wl} vs {wr} ({top} / {bottom})"
        );
    }

    #[test]
    fn screen_anchor_detects_all_six_monitor_zones() {
        let area = Rect::from_min_max(pos2(0.0, 0.0), pos2(1920.0, 1040.0));
        let pill_at = |x: f32, y: f32| Rect::from_center_size(pos2(x, y), vec2(120.0, 38.0));
        assert_eq!(
            compute_screen_anchor(pill_at(140.0, 80.0), area, 448.0),
            (0.0, false)
        );
        assert_eq!(
            compute_screen_anchor(pill_at(960.0, 80.0), area, 448.0),
            (0.5, false)
        );
        assert_eq!(
            compute_screen_anchor(pill_at(1800.0, 80.0), area, 448.0),
            (1.0, false)
        );
        assert_eq!(
            compute_screen_anchor(pill_at(140.0, 950.0), area, 448.0),
            (0.0, true)
        );
        assert_eq!(
            compute_screen_anchor(pill_at(960.0, 950.0), area, 448.0),
            (0.5, true)
        );
        assert_eq!(
            compute_screen_anchor(pill_at(1800.0, 950.0), area, 448.0),
            (1.0, true)
        );
    }

    #[test]
    fn instrumental_progress_ramps_from_zero_to_one_during_intro_and_breaks() {
        let lyrics = crate::lyrics::Lyrics {
            lines: vec![
                crate::lyrics::Line {
                    start: 6000,
                    dur: 2000,
                    text: "First line".into(),
                    ..Default::default()
                },
                crate::lyrics::Line {
                    start: 14000,
                    dur: 2000,
                    text: "Second line".into(),
                    ..Default::default()
                },
            ],
            sync: crate::lyrics::Sync::Line,
            provider: crate::lyrics::Provider::LrclibSynced,
            language: None,
            songwriters: Vec::new(),
            unison: None,
        };
        assert!(matches!(
            pill_timeline_at(&lyrics, 3000),
            PillTimeline::Instrumental { progress, .. } if (progress - 0.5).abs() < 0.01
        ));
        assert!(matches!(
            pill_timeline_at(&lyrics, 6500),
            PillTimeline::Vocals(..)
        ));
        // Gap is 6000ms (>= 5000ms): interlude starts at 8000 + 1000 grace = 9000 -> 14000 (midpoint 11500).
        assert!(matches!(
            pill_timeline_at(&lyrics, 11500),
            PillTimeline::Instrumental { progress, .. } if (progress - 0.5).abs() < 0.02
        ));
        // 4.0s after 16000 (< 5.0s outro threshold) keeps final vocal line.
        assert!(matches!(
            pill_timeline_at(&lyrics, 20000),
            PillTimeline::Vocals(..)
        ));
        // 5.5s after 16000 (> 5.0s outro threshold) returns to Idle ("Title - Artist").
        assert!(matches!(
            pill_timeline_at(&lyrics, 21500),
            PillTimeline::Idle
        ));
    }

    #[test]
    fn five_second_no_lyric_threshold_holds_short_gaps_and_previews_short_intro() {
        let lyrics = crate::lyrics::Lyrics {
            lines: vec![
                crate::lyrics::Line {
                    start: 3000,
                    dur: 2000,
                    text: "Line one".into(),
                    ..Default::default()
                },
                crate::lyrics::Line {
                    start: 9200,
                    dur: 1800,
                    text: "Line two".into(),
                    ..Default::default()
                },
            ],
            sync: crate::lyrics::Sync::Line,
            provider: crate::lyrics::Provider::LrclibSynced,
            language: None,
            songwriters: Vec::new(),
            unison: None,
        };
        // Short intro (< 5s): previews Line one instead of flashing "Title - Artist".
        assert!(matches!(
            pill_timeline_at(&lyrics, 1000),
            PillTimeline::Vocals(line, _, _) if line.text == "Line one"
        ));
        // Short inter-line gap (4200ms < 5000ms): holds Line one until Line two starts.
        assert!(matches!(
            pill_timeline_at(&lyrics, 7500),
            PillTimeline::Vocals(line, _, _) if line.text == "Line one"
        ));
    }

    #[test]
    fn richsynced_zero_line_dur_preserves_word_by_word_progression() {
        let part = |start: i32, dur: i32, text: &str| crate::lyrics::Part {
            start,
            dur,
            text: text.into(),
            bg: false,
        };
        // A line with no duration of its own and start-only parts.
        let line = crate::lyrics::Line {
            start: 1000,
            dur: 0,
            text: "one two three".into(),
            parts: vec![
                part(1000, 0, "one "),
                part(1600, 0, "two "),
                part(2300, 0, "three"),
            ],
            ..Default::default()
        };
        let words = build_pill_display_words(&line, None);
        assert_eq!(words.len(), 3);
        let slices: Vec<&PillWordSlice> = words.iter().flat_map(|w| &w.slices).collect();
        for pair in slices.windows(2) {
            assert!(pair[0].start_ms < pair[1].start_ms);
            assert_eq!(pair[0].end_ms, pair[1].start_ms);
        }
        assert!(slices.iter().all(|s| s.end_ms - s.start_ms >= 180));

        // Collapsed timing falls back to a proportional spread over the line.
        let flat = crate::lyrics::Line {
            start: 0,
            dur: 0,
            text: "alpha beta gamma delta".into(),
            parts: vec![
                part(0, 0, "alpha "),
                part(10, 0, "beta "),
                part(20, 0, "gamma "),
                part(30, 0, "delta"),
            ],
            ..Default::default()
        };
        let next = crate::lyrics::Line {
            start: 4000,
            dur: 1000,
            text: "next".into(),
            ..Default::default()
        };
        let words = build_pill_display_words(&flat, Some(&next));
        let slices: Vec<&PillWordSlice> = words.iter().flat_map(|w| &w.slices).collect();
        assert!(slices.last().unwrap().end_ms - slices[0].start_ms >= 1_000);
    }
}
