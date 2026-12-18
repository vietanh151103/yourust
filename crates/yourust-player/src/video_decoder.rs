//! Dedicated-thread `libmpv2` software frame decoder synced with audio playback.

use crate::engine::{build_ytdl_raw_options, PlayerError};
use libmpv2::events::Event;
use libmpv2::Mpv;
use log::{debug, info, warn};
use std::ffi::{c_int, c_uint, c_void};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const MPV_RENDER_PARAM_INVALID: c_uint = 0;
const MPV_RENDER_PARAM_API_TYPE: c_uint = 1;
const MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME: c_uint = 12;
const MPV_RENDER_PARAM_SW_SIZE: c_uint = 17;
const MPV_RENDER_PARAM_SW_FORMAT: c_uint = 18;
const MPV_RENDER_PARAM_SW_STRIDE: c_uint = 19;
const MPV_RENDER_PARAM_SW_POINTER: c_uint = 20;
const MPV_RENDER_UPDATE_FRAME: u64 = 1;

const MAX_RENDER_HEIGHT: u32 = 720;
const MAX_RENDER_WIDTH: u32 = 1280;
const MIN_RENDER_DIM: u32 = 64;
const HARD_SEEK_DRIFT_SECS: f64 = 2.0;
const SOFT_SYNC_ENTER_SECS: f64 = 0.20;
const SOFT_SYNC_EXIT_SECS: f64 = 0.08;
const SEEK_COOLDOWN: Duration = Duration::from_secs(3);
const STARTUP_GRACE: Duration = Duration::from_millis(1200);
const SYNC_CHECK_INTERVAL: Duration = Duration::from_millis(250);
const STALL_FALLBACK_TIMEOUT: Duration = Duration::from_secs(8);

#[repr(C)]
struct MpvRenderContext {
    _opaque: [u8; 0],
}

#[repr(C)]
#[derive(Copy, Clone)]
struct MpvRenderParam {
    type_: c_uint,
    data: *mut c_void,
}

#[link(name = "mpv")]
unsafe extern "C" {
    fn mpv_render_context_create(
        res: *mut *mut MpvRenderContext,
        mpv: *mut c_void,
        params: *mut MpvRenderParam,
    ) -> c_int;
    fn mpv_render_context_update(ctx: *mut MpvRenderContext) -> u64;
    fn mpv_render_context_render(ctx: *mut MpvRenderContext, params: *mut MpvRenderParam) -> c_int;
    fn mpv_render_context_report_swap(ctx: *mut MpvRenderContext);
    fn mpv_render_context_free(ctx: *mut MpvRenderContext);
}

struct RenderContextGuard {
    ptr: *mut MpvRenderContext,
}

impl RenderContextGuard {
    fn create_sw(mpv: &Mpv) -> Result<Self, String> {
        let mut ctx: *mut MpvRenderContext = ptr::null_mut();
        let api_type = b"sw\0";
        let mut params = [
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_API_TYPE,
                data: api_type.as_ptr() as *mut c_void,
            },
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_INVALID,
                data: ptr::null_mut(),
            },
        ];
        // SAFETY: `mpv.ctx` is a valid non-null `mpv_handle` owned by `&Mpv`, `params` is
        // terminated by `MPV_RENDER_PARAM_INVALID`, and `api_type` is NUL-terminated `"sw"`.
        let status = unsafe {
            mpv_render_context_create(
                &mut ctx,
                mpv.ctx.as_ptr().cast::<c_void>(),
                params.as_mut_ptr(),
            )
        };
        if status < 0 || ctx.is_null() {
            return Err(format!(
                "mpv_render_context_create failed with code {status}"
            ));
        }
        Ok(Self { ptr: ctx })
    }

    fn update(&self) -> u64 {
        // SAFETY: `self.ptr` is a valid initialized `mpv_render_context` owned exclusively by this thread.
        unsafe { mpv_render_context_update(self.ptr) }
    }

    fn report_swap(&self) {
        // SAFETY: `self.ptr` is a valid initialized `mpv_render_context` owned exclusively by this thread.
        unsafe { mpv_render_context_report_swap(self.ptr) };
    }

    fn render_rgba(&self, width: u32, height: u32, buf: &mut Vec<u8>) -> Result<(), c_int> {
        let mut stride: usize = (width as usize) * 4;
        let needed = stride * (height as usize);
        if buf.len() != needed {
            buf.resize(needed, 0);
        }
        let mut size = [width as c_int, height as c_int];
        let format = b"rgb0\0";
        let mut block_for_target_time: c_int = 0;
        let mut params = [
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_SW_SIZE,
                data: size.as_mut_ptr().cast::<c_void>(),
            },
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_SW_FORMAT,
                data: format.as_ptr() as *mut c_void,
            },
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_SW_STRIDE,
                data: (&mut stride as *mut usize).cast::<c_void>(),
            },
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_SW_POINTER,
                data: buf.as_mut_ptr().cast::<c_void>(),
            },
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
                data: (&mut block_for_target_time as *mut c_int).cast::<c_void>(),
            },
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_INVALID,
                data: ptr::null_mut(),
            },
        ];
        // SAFETY: All pointers in `params` remain valid for the duration of this synchronous call
        // and `buf` holds at least `stride * height` writable bytes.
        let status = unsafe { mpv_render_context_render(self.ptr, params.as_mut_ptr()) };
        if status < 0 {
            return Err(status);
        }
        // `rgb0` leaves the 4th byte undefined; force opaque alpha for `egui::ColorImage`.
        for px in buf.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        self.report_swap();
        Ok(())
    }
}

impl Drop for RenderContextGuard {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            // SAFETY: Freed strictly on the owning thread before `Mpv` drops.
            unsafe { mpv_render_context_free(self.ptr) };
            self.ptr = ptr::null_mut();
        }
    }
}

/// Shared atomic audio-clock snapshot consumed by [`VideoFrameDecoder`].
pub struct VideoSyncState {
    playing: AtomicBool,
    position_ms: AtomicU64,
    speed_bits: AtomicU32,
    closed: AtomicBool,
}

impl Default for VideoSyncState {
    fn default() -> Self {
        Self::new()
    }
}

impl VideoSyncState {
    pub fn new() -> Self {
        Self {
            playing: AtomicBool::new(false),
            position_ms: AtomicU64::new(0),
            speed_bits: AtomicU32::new(1.0f32.to_bits()),
            closed: AtomicBool::new(false),
        }
    }

    pub fn update(&self, playing: bool, position_ms: u64, speed: f32) {
        self.playing.store(playing, Ordering::Release);
        self.position_ms.store(position_ms, Ordering::Release);
        self.speed_bits
            .store(speed.clamp(0.25, 4.0).to_bits(), Ordering::Release);
    }

    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
    }

    fn snapshot(&self) -> (bool, u64, f32, bool) {
        let playing = self.playing.load(Ordering::Acquire);
        let pos_ms = self.position_ms.load(Ordering::Acquire);
        let speed = f32::from_bits(self.speed_bits.load(Ordering::Acquire)).clamp(0.25, 4.0);
        let closed = self.closed.load(Ordering::Acquire);
        (playing, pos_ms, speed, closed)
    }
}

/// Latest RGBA video frame decoded by `libmpv2`.
#[derive(Clone, Debug)]
pub struct DecodedVideoFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub serial: u64,
}

/// Background software-rendered `libmpv2` video frame decoder.
pub struct VideoFrameDecoder {
    sync: Arc<VideoSyncState>,
    latest: Arc<Mutex<Option<DecodedVideoFrame>>>,
    failed: Arc<AtomicBool>,
    video_height: Arc<AtomicU32>,
    worker: Option<JoinHandle<()>>,
}

impl VideoFrameDecoder {
    /// Spawns a muted `libmpv2` video-only decoder synced to `sync`.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn(
        source_url: String,
        user_agent: Option<String>,
        yt_dlp_path: Option<PathBuf>,
        cookie_file: Option<PathBuf>,
        max_height: u32,
        ready_at: Option<Instant>,
        fallback_watch_url: Option<String>,
        sync: Arc<VideoSyncState>,
    ) -> Self {
        let latest = Arc::new(Mutex::new(None));
        let failed = Arc::new(AtomicBool::new(false));
        let video_height = Arc::new(AtomicU32::new(max_height));

        let latest_bg = Arc::clone(&latest);
        let failed_bg = Arc::clone(&failed);
        let height_bg = Arc::clone(&video_height);
        let sync_bg = Arc::clone(&sync);

        let spawn_res = thread::Builder::new()
            .name("yourust-video".to_string())
            .spawn(move || {
                if let Err(err) = run_decoder_loop(
                    &source_url,
                    user_agent.as_deref(),
                    yt_dlp_path.as_deref(),
                    cookie_file.as_deref(),
                    max_height,
                    ready_at,
                    fallback_watch_url.as_deref(),
                    &sync_bg,
                    &latest_bg,
                    &height_bg,
                ) {
                    warn!("video decoder stopped with error: {err}");
                    failed_bg.store(true, Ordering::Release);
                }
            });

        let worker = match spawn_res {
            Ok(h) => Some(h),
            Err(err) => {
                warn!("failed to spawn video decoder thread: {err}");
                failed.store(true, Ordering::Release);
                None
            }
        };

        Self {
            sync,
            latest,
            failed,
            video_height,
            worker,
        }
    }

    pub fn take_latest(&self) -> Option<DecodedVideoFrame> {
        let mut guard = self.latest.lock().ok()?;
        guard.take()
    }

    pub fn failed(&self) -> bool {
        self.failed.load(Ordering::Acquire)
    }

    pub fn height(&self) -> u32 {
        self.video_height.load(Ordering::Acquire)
    }

    /// Signals shutdown and waits for the decoder thread to exit (intended for tests).
    pub fn shutdown(mut self) {
        self.sync.close();
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for VideoFrameDecoder {
    fn drop(&mut self) {
        self.sync.close();
    }
}

fn clamp_render_dimensions(raw_w: i64, raw_h: i64, max_height: u32) -> (u32, u32) {
    let cap_h = if max_height == 0 {
        MAX_RENDER_HEIGHT
    } else {
        max_height.clamp(MIN_RENDER_DIM, MAX_RENDER_HEIGHT)
    };
    if raw_w <= 0 || raw_h <= 0 {
        return (640, cap_h.clamp(MIN_RENDER_DIM, 360));
    }
    let w = raw_w as f64;
    let h = raw_h as f64;
    let scale_h = (cap_h as f64) / h;
    let scale_w = (MAX_RENDER_WIDTH as f64) / w;
    let scale = scale_h.min(scale_w).min(1.0);
    let out_w = ((w * scale).round() as u32).max(MIN_RENDER_DIM);
    let out_h = ((h * scale).round() as u32).max(MIN_RENDER_DIM);
    // Align width to even pixels for clean YUV->RGB strides.
    ((out_w + 1) & !1, (out_h + 1) & !1)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum SyncAction {
    None,
    AdjustSpeed(f32),
    HardSeek,
}

fn compute_sync_action(drift_secs: f64, base_speed: f32, can_seek: bool) -> SyncAction {
    let abs_drift = drift_secs.abs();
    if abs_drift > HARD_SEEK_DRIFT_SECS {
        if can_seek {
            SyncAction::HardSeek
        } else {
            SyncAction::None
        }
    } else if abs_drift > SOFT_SYNC_ENTER_SECS {
        let factor = 1.0 + (drift_secs * 0.25).clamp(-0.08, 0.08);
        let target = (f64::from(base_speed) * factor).clamp(0.25, 4.0) as f32;
        SyncAction::AdjustSpeed(target)
    } else if abs_drift <= SOFT_SYNC_EXIT_SECS {
        SyncAction::AdjustSpeed(base_speed)
    } else {
        SyncAction::None
    }
}

#[allow(clippy::too_many_arguments)]
fn run_decoder_loop(
    source_url: &str,
    user_agent: Option<&str>,
    yt_dlp_path: Option<&Path>,
    cookie_file: Option<&Path>,
    max_height: u32,
    ready_at: Option<Instant>,
    fallback_watch_url: Option<&str>,
    sync: &VideoSyncState,
    latest: &Mutex<Option<DecodedVideoFrame>>,
    height_out: &AtomicU32,
) -> Result<(), PlayerError> {
    if let Some(target_ready) = ready_at {
        while Instant::now() < target_ready {
            if sync.snapshot().3 {
                return Ok(());
            }
            let remaining = target_ready.saturating_duration_since(Instant::now());
            thread::sleep(Duration::from_millis(25).min(remaining));
        }
    }

    let raw_opts = build_ytdl_raw_options("node", cookie_file)?;
    let (init_playing, init_pos_ms, init_speed, init_closed) = sync.snapshot();
    if init_closed {
        return Ok(());
    }

    let yt_dlp_exe = yt_dlp_path
        .map(Path::to_path_buf)
        .filter(|p| p.exists())
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|d| d.join("yt-dlp.exe")))
                .filter(|p| p.exists())
        })
        .or_else(|| {
            let local = PathBuf::from("bin").join("yt-dlp.exe");
            local.exists().then_some(local)
        });
    let initial_ytdl = crate::resolver::needs_stream_resolution(source_url);
    let cap_h = if max_height == 0 {
        MAX_RENDER_HEIGHT
    } else {
        max_height.clamp(144, 1080)
    };
    let ytdl_fmt = crate::resolver::select_video_only_format_expr(cap_h);
    info!(
        "video decoder starting: mode={} max_height={} has_yt_dlp={} init_playing={}",
        if initial_ytdl { "ytdl" } else { "direct" },
        cap_h,
        yt_dlp_exe.is_some(),
        init_playing
    );

    // Declare `mpv` BEFORE `render_ctx` so Rust drops `render_ctx` first.
    let mpv = Mpv::with_initializer(|init| {
        init.set_option("load-scripts", "yes")?;
        let _ = init.set_option("load-stats-overlay", "no");
        let _ = init.set_option("load-auto-profiles", "no");
        let _ = init.set_option("load-console", "no");
        init.set_option("vo", "libmpv")?;
        init.set_option("ao", "null")?;
        init.set_option("audio", "no")?;
        init.set_option("hwdec", "no")?;
        init.set_option("vd-lavc-threads", "4")?;
        init.set_option("hr-seek", "no")?;
        init.set_option("framedrop", "vo")?;
        init.set_option("terminal", "no")?;
        init.set_option("msg-level", "all=error")?;
        init.set_option("keep-open", "yes")?;
        init.set_option("cache", "yes")?;
        init.set_option("demuxer-max-bytes", "12MiB")?;
        let _ = init.set_option("demuxer-max-back-bytes", "2MiB");
        init.set_option("demuxer-readahead-secs", "5")?;
        init.set_option("network-timeout", "15")?;
        init.set_option(
            "demuxer-lavf-o",
            "reconnect=1,reconnect_streamed=1,reconnect_delay_max=5",
        )?;
        init.set_option("pause", if init_playing { "no" } else { "yes" })?;
        init.set_option("speed", f64::from(init_speed))?;
        if init_pos_ms > 250 {
            let start = format!("+{:.3}", (init_pos_ms as f64) / 1000.0);
            init.set_option("start", start.as_str())?;
        }
        if let Some(ua) = user_agent.filter(|s| !s.trim().is_empty()) {
            init.set_option("user-agent", ua)?;
        }
        init.set_option("ytdl", if initial_ytdl { "yes" } else { "no" })?;
        init.set_option("ytdl-format", ytdl_fmt.as_str())?;
        init.set_option("ytdl-raw-options", raw_opts.as_str())?;
        if let Some(ref path) = yt_dlp_exe {
            if let Some(path_str) = path.to_str() {
                init.set_option(
                    "script-opts",
                    format!("ytdl_hook-ytdl_path={}", path_str.replace('\\', "/")).as_str(),
                )?;
            }
        }
        Ok(())
    })
    .map_err(|e| PlayerError::MpvInit(e.to_string()))?;

    let render_ctx = RenderContextGuard::create_sw(&mpv).map_err(PlayerError::MpvInit)?;

    mpv.command("loadfile", &[source_url, "replace"])
        .map_err(|e| PlayerError::MpvInit(e.to_string()))?;

    let mut last_playing = init_playing;
    let mut last_base_speed = init_speed;
    let mut last_applied_speed = init_speed;
    let mut loaded_at: Option<Instant> = None;
    let mut load_started_at = Instant::now();
    let mut last_frame_at: Option<Instant> = None;
    let mut playing_since: Option<Instant> = init_playing.then(Instant::now);
    let mut pending_render = false;
    let mut retried_fallback = false;
    let mut last_seek = Instant::now() - SEEK_COOLDOWN;
    let mut last_sync_check = Instant::now() - SYNC_CHECK_INTERVAL;
    let mut render_buf: Vec<u8> = Vec::new();
    let mut serial: u64 = 0;

    let trigger_fallback = |reason: &str,
                            loaded_at: &mut Option<Instant>,
                            last_frame_at: &mut Option<Instant>,
                            pending_render: &mut bool,
                            load_started_at: &mut Instant,
                            retried_fallback: &mut bool|
     -> bool {
        if *retried_fallback {
            return false;
        }
        let Some(fb_url) = fallback_watch_url else {
            return false;
        };
        *retried_fallback = true;
        *loaded_at = None;
        *last_frame_at = None;
        *pending_render = false;
        *load_started_at = Instant::now();
        warn!("video decoder {reason}; falling back to ytdl_hook");
        let _ = mpv.set_property("user-agent", "");
        let _ = mpv.set_property("ytdl", "yes");
        let (_, live_pos_ms, _, _) = sync.snapshot();
        if live_pos_ms > 250 {
            let start = format!("+{:.3}", (live_pos_ms as f64) / 1000.0);
            let _ = mpv.set_property("start", start.as_str());
        } else {
            let _ = mpv.set_property("start", "none");
        }
        mpv.command("loadfile", &[fb_url, "replace"]).is_ok()
    };

    loop {
        let (playing, pos_ms, speed, closed) = sync.snapshot();
        if closed {
            break;
        }

        while let Some(ev_res) = mpv.wait_event(0.0) {
            match ev_res {
                Ok(Event::FileLoaded) => {
                    let now = Instant::now();
                    loaded_at = Some(now);
                    last_seek = now;
                    last_sync_check = now;
                    let _ = mpv.set_property("start", "none");
                    let dwidth = mpv.get_property::<i64>("dwidth").unwrap_or(0);
                    let dheight = mpv.get_property::<i64>("dheight").unwrap_or(0);
                    if dheight > 0 {
                        height_out.store(dheight as u32, Ordering::Release);
                    }
                    info!("video decoder FileLoaded ({dwidth}x{dheight})");
                    let (_, live_pos_ms, _, _) = sync.snapshot();
                    let mut target_pos = (live_pos_ms as f64) / 1000.0;
                    if let Ok(dur) = mpv.get_property::<f64>("duration") {
                        if dur.is_finite() && dur > 0.5 {
                            target_pos = target_pos.min((dur - 0.25).max(0.0));
                        }
                    }
                    if let Ok(cur_pos) = mpv.get_property::<f64>("time-pos") {
                        if (target_pos - cur_pos).abs() > 1.0 {
                            let secs = format!("{target_pos:.3}");
                            let _ = mpv.command("seek", &[secs.as_str(), "absolute+keyframes"]);
                            last_seek = Instant::now();
                        }
                    }
                }
                Ok(Event::EndFile(reason)) => {
                    if reason == libmpv2::mpv_end_file_reason::Error {
                        if trigger_fallback(
                            "hit mpv EndFile(Error)",
                            &mut loaded_at,
                            &mut last_frame_at,
                            &mut pending_render,
                            &mut load_started_at,
                            &mut retried_fallback,
                        ) {
                            continue;
                        }
                        return Err(PlayerError::MpvInit("mpv video playback error".to_string()));
                    }
                }
                Ok(Event::Shutdown) => return Ok(()),
                Ok(_) => {}
                Err(err) => {
                    debug!("video mpv event warning: {err}");
                    break;
                }
            }
        }

        if playing != last_playing {
            last_playing = playing;
            playing_since = playing.then(Instant::now);
            let _ = mpv.set_property("pause", !playing);
        }
        if (speed - last_base_speed).abs() >= 0.01 {
            last_base_speed = speed;
            last_applied_speed = speed;
            let _ = mpv.set_property("speed", f64::from(speed));
        }

        if let Some(loaded_since) = loaded_at {
            if last_sync_check.elapsed() >= SYNC_CHECK_INTERVAL {
                last_sync_check = Instant::now();
                let cache_paused = mpv
                    .get_property::<bool>("paused-for-cache")
                    .unwrap_or(false);
                let seeking = mpv.get_property::<bool>("seeking").unwrap_or(false);
                let eof_reached = mpv.get_property::<bool>("eof-reached").unwrap_or(false);
                if !cache_paused && !seeking && !eof_reached {
                    if let Ok(cur_pos) = mpv.get_property::<f64>("time-pos") {
                        let mut target_pos = (pos_ms as f64) / 1000.0;
                        if let Ok(dur) = mpv.get_property::<f64>("duration") {
                            if dur.is_finite() && dur > 0.5 {
                                target_pos = target_pos.min((dur - 0.25).max(0.0));
                            }
                        }
                        let can_seek = loaded_since.elapsed() >= STARTUP_GRACE
                            && last_seek.elapsed() >= SEEK_COOLDOWN;
                        match compute_sync_action(target_pos - cur_pos, speed, can_seek) {
                            SyncAction::HardSeek => {
                                let secs = format!("{target_pos:.3}");
                                let _ = mpv.command("seek", &[secs.as_str(), "absolute+keyframes"]);
                                last_seek = Instant::now();
                                if (last_applied_speed - speed).abs() >= 0.005 {
                                    last_applied_speed = speed;
                                    let _ = mpv.set_property("speed", f64::from(speed));
                                }
                            }
                            SyncAction::AdjustSpeed(adj) => {
                                if playing && (adj - last_applied_speed).abs() >= 0.005 {
                                    last_applied_speed = adj;
                                    let _ = mpv.set_property("speed", f64::from(adj));
                                }
                            }
                            SyncAction::None => {}
                        }
                    }
                }
            }
        }

        let update_flags = render_ctx.update();
        if (update_flags & MPV_RENDER_UPDATE_FRAME) != 0 {
            pending_render = true;
        }
        if pending_render {
            let raw_w = mpv.get_property::<i64>("dwidth").unwrap_or(0);
            let raw_h = mpv.get_property::<i64>("dheight").unwrap_or(0);
            if raw_w > 0 && raw_h > 0 {
                let (rw, rh) = clamp_render_dimensions(raw_w, raw_h, max_height);
                if render_ctx.render_rgba(rw, rh, &mut render_buf).is_ok() {
                    serial = serial.saturating_add(1);
                    pending_render = false;
                    last_frame_at = Some(Instant::now());
                    if serial == 1 {
                        info!("video decoder first frame rendered ({rw}x{rh})");
                    }
                    if let Ok(mut guard) = latest.lock() {
                        let recycled = guard.take().map(|prev| prev.rgba);
                        *guard = Some(DecodedVideoFrame {
                            width: rw,
                            height: rh,
                            rgba: std::mem::take(&mut render_buf),
                            serial,
                        });
                        if let Some(old_buf) = recycled {
                            render_buf = old_buf;
                        }
                    }
                }
            }
        }

        let eof_reached = mpv.get_property::<bool>("eof-reached").unwrap_or(false);
        let stalled_no_first_frame = serial == 0
            && playing_since.is_some_and(|t| t.elapsed() >= STALL_FALLBACK_TIMEOUT)
            && load_started_at.elapsed() >= STALL_FALLBACK_TIMEOUT;
        let stalled_frozen_frames = serial > 0
            && last_frame_at.is_some_and(|t| t.elapsed() >= STALL_FALLBACK_TIMEOUT)
            && playing_since.is_some_and(|t| t.elapsed() >= STALL_FALLBACK_TIMEOUT);
        if playing && !eof_reached && (stalled_no_first_frame || stalled_frozen_frames) {
            let reason = if serial == 0 {
                "timed out before first frame"
            } else {
                "stalled without new frames"
            };
            let _ = trigger_fallback(
                reason,
                &mut loaded_at,
                &mut last_frame_at,
                &mut pending_render,
                &mut load_started_at,
                &mut retried_fallback,
            );
        }

        thread::sleep(Duration::from_millis(if playing { 8 } else { 40 }));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn write_test_bmp(path: &Path, width: u32, height: u32) {
        let row_bytes = (width * 3).div_ceil(4) * 4;
        let pixel_size = row_bytes * height;
        let file_size = 54 + pixel_size;
        let mut buf = Vec::with_capacity(file_size as usize);
        buf.extend_from_slice(b"BM");
        buf.extend_from_slice(&file_size.to_le_bytes());
        buf.extend_from_slice(&[0u8; 4]);
        buf.extend_from_slice(&54u32.to_le_bytes());
        // DIB header (BITMAPINFOHEADER, 40 bytes)
        buf.extend_from_slice(&40u32.to_le_bytes());
        buf.extend_from_slice(&(width as i32).to_le_bytes());
        buf.extend_from_slice(&(height as i32).to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&24u16.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&pixel_size.to_le_bytes());
        buf.extend_from_slice(&[0u8; 16]);
        for y in 0..height {
            for x in 0..width {
                // BGR order in BMP
                buf.push(((x * 3) & 0xff) as u8);
                buf.push(((y * 5) & 0xff) as u8);
                buf.push(0x90);
            }
            while (buf.len() - 54) % (row_bytes as usize) != 0 {
                buf.push(0);
            }
        }
        fs::write(path, buf).expect("write test bmp");
    }

    #[test]
    fn decodes_rgba_frame_from_local_media_via_mpv_sw_renderer() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("yourust-video-test-{unique}"));
        fs::create_dir_all(&dir).expect("create temp dir");
        let bmp_path = dir.join("frame.bmp");
        write_test_bmp(&bmp_path, 160, 90);

        let sync = Arc::new(VideoSyncState::new());
        sync.update(true, 0, 1.0);
        let decoder = VideoFrameDecoder::spawn(
            bmp_path.to_string_lossy().into_owned(),
            None,
            None,
            None,
            360,
            None,
            None,
            Arc::clone(&sync),
        );

        let deadline = Instant::now() + Duration::from_secs(6);
        let mut frame = None;
        while Instant::now() < deadline {
            assert!(!decoder.failed(), "decoder reported failure");
            if let Some(f) = decoder.take_latest() {
                frame = Some(f);
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }

        let decoded = frame.expect("expected decoded RGBA frame from local BMP");
        assert!(decoded.width >= 64 && decoded.height >= 64);
        assert_eq!(
            decoded.rgba.len(),
            (decoded.width as usize) * (decoded.height as usize) * 4
        );
        assert!(decoded.serial >= 1);
        assert!(decoded
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .all(|px| px[3] == 255));

        decoder.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn clamps_render_dimensions_preserving_aspect_and_min_bounds() {
        assert_eq!(clamp_render_dimensions(1920, 1080, 480), (854, 480));
        assert_eq!(clamp_render_dimensions(1920, 1080, 1080), (1280, 720));
        assert_eq!(clamp_render_dimensions(320, 240, 480), (320, 240));
    }

    #[test]
    fn sync_action_uses_soft_speed_for_small_drift_and_exact_seek_for_large_jumps() {
        assert_eq!(
            compute_sync_action(0.05, 1.0, true),
            SyncAction::AdjustSpeed(1.0)
        );
        assert_eq!(compute_sync_action(0.14, 1.0, true), SyncAction::None);
        match compute_sync_action(0.6, 1.0, true) {
            SyncAction::AdjustSpeed(s) => assert!(s > 1.0 && s <= 1.08, "unexpected speed {s}"),
            other => panic!("expected smooth speedup, got {other:?}"),
        }
        match compute_sync_action(-0.6, 1.0, true) {
            SyncAction::AdjustSpeed(s) => {
                assert!((0.92..1.0).contains(&s), "unexpected speed {s}");
            }
            other => panic!("expected smooth slowdown, got {other:?}"),
        }
        assert_eq!(compute_sync_action(2.2, 1.0, false), SyncAction::None);
        assert_eq!(compute_sync_action(2.2, 1.0, true), SyncAction::HardSeek);
    }

    #[test]
    fn waits_for_epbp_ready_at_and_exits_quickly_when_closed() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("yourust-video-epbp-test-{unique}"));
        fs::create_dir_all(&dir).expect("create temp dir");
        let bmp_path = dir.join("frame.bmp");
        write_test_bmp(&bmp_path, 160, 90);
        let bmp_str = bmp_path.to_string_lossy().into_owned();

        // Part A: waits for short ready_at before decoding a frame.
        let sync_short = Arc::new(VideoSyncState::new());
        sync_short.update(true, 0, 1.0);
        let started = Instant::now();
        let decoder = VideoFrameDecoder::spawn(
            bmp_str.clone(),
            None,
            None,
            None,
            360,
            Some(started + Duration::from_millis(220)),
            None,
            Arc::clone(&sync_short),
        );

        let deadline = Instant::now() + Duration::from_secs(6);
        let mut frame = None;
        while Instant::now() < deadline {
            assert!(!decoder.failed(), "decoder reported failure");
            if let Some(f) = decoder.take_latest() {
                frame = Some(f);
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert!(frame.is_some(), "expected decoded frame after ready_at");
        assert!(
            started.elapsed() >= Duration::from_millis(180),
            "decoder rendered before ready_at"
        );
        decoder.shutdown();

        // Part B: long ready_at exits promptly on shutdown without blocking.
        let sync_long = Arc::new(VideoSyncState::new());
        sync_long.update(true, 0, 1.0);
        let decoder_long = VideoFrameDecoder::spawn(
            bmp_str,
            None,
            None,
            None,
            360,
            Some(Instant::now() + Duration::from_secs(10)),
            None,
            Arc::clone(&sync_long),
        );
        let stop_started = Instant::now();
        decoder_long.shutdown();
        assert!(
            stop_started.elapsed() < Duration::from_millis(500),
            "expected prompt shutdown during ready_at wait"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    fn write_test_y4m(path: &Path, width: u32, height: u32, frames: usize) {
        let mut data = format!("YUV4MPEG2 W{width} H{height} F25:1 Ip C420jpeg\n").into_bytes();
        let y_len = (width * height) as usize;
        let uv_len = y_len / 2;
        let uv_plane = vec![128u8; uv_len];
        for i in 0..frames {
            data.extend_from_slice(b"FRAME\n");
            let luma = ((20 + i * 4) % 235) as u8;
            data.extend(std::iter::repeat_n(luma, y_len));
            data.extend_from_slice(&uv_plane);
        }
        fs::write(path, data).expect("write test y4m");
    }

    #[test]
    fn advances_multiple_distinct_frames_from_local_y4m_video() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join(format!("test-video-y4m-{unique}"));
        fs::create_dir_all(&dir).expect("create temp dir");
        let y4m_path = dir.join("probe.y4m");
        write_test_y4m(&y4m_path, 64, 64, 50);

        let sync = Arc::new(VideoSyncState::new());
        sync.update(false, 0, 1.0);
        let decoder = VideoFrameDecoder::spawn(
            y4m_path.to_string_lossy().into_owned(),
            None,
            None,
            None,
            360,
            None,
            None,
            Arc::clone(&sync),
        );

        thread::sleep(Duration::from_millis(150));
        let started = Instant::now();
        let mut frames = 0usize;
        let mut prev_serial = 0u64;
        let mut distinct_r = std::collections::HashSet::new();

        while started.elapsed() < Duration::from_millis(1400) {
            assert!(!decoder.failed(), "decoder reported failure");
            let pos_ms = started.elapsed().as_millis() as u64;
            sync.update(true, pos_ms, 1.0);
            if let Some(frame) = decoder.take_latest() {
                assert!(frame.serial > prev_serial, "frame serial did not advance");
                prev_serial = frame.serial;
                distinct_r.insert(frame.rgba[0]);
                frames += 1;
                if frames >= 12 && distinct_r.len() >= 8 {
                    break;
                }
            }
            thread::sleep(Duration::from_millis(16));
        }

        decoder.shutdown();
        let _ = fs::remove_dir_all(&dir);

        assert!(frames >= 8, "expected at least 8 frames, got {frames}");
        assert!(
            distinct_r.len() >= 6,
            "expected at least 6 distinct luma frames, got {}",
            distinct_r.len()
        );
    }
}
