//! Asynchronous YouTube stream URL extraction, bounded TTL cache, and queue prefetching.

use log::{debug, info, warn};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MAX_CACHE_ENTRIES: usize = 64;
const MAX_PREFETCH_BATCH: usize = 3;
const MAX_PREFETCH_PENDING: usize = 6;
pub const DEFAULT_PREFETCH_INTERVAL: Duration = Duration::from_millis(1500);
const DEFAULT_STREAM_TTL: Duration = Duration::from_secs(45 * 60);
const MIN_STREAM_TTL_SECS: u64 = 60;
const MAX_STREAM_TTL_SECS: u64 = 7200;
const TTL_SAFETY_MARGIN_SECS: u64 = 300;
const RATE_LIMIT_COOLDOWN: Duration = Duration::from_secs(300);
/// Server-side activation wait required by YouTube when a stream URL carries `epbp=1` (6s + margin).
pub const EPBP_ACTIVATION_DELAY: Duration = Duration::from_millis(6200);
const YT_DLP_PRINT_TEMPLATE: &str =
    "%(id)s\t%(duration)s\t%(http_headers)j\t%(requested_formats.0.url)s\t%(requested_formats.1.url)s\t%(url)s";

/// Active playback media mode: Audio-only (`Bài hát`) or synchronized GPU `Video` window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MediaMode {
    #[default]
    Audio,
    Video,
}

type CacheKey = (String, MediaMode);

/// Resolved direct stream URLs ready to hand directly to `mpv`.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedStream {
    pub stream_url: String,
    /// Separate audio stream URL when adaptive `Video` resolves `bestvideo+bestaudio`.
    pub audio_url: Option<String>,
    pub user_agent: Option<String>,
    pub duration_secs: Option<f64>,
    pub expires_at: Instant,
    /// Earliest instant `mpv` may request the stream without hitting HTTP 403 (`epbp=1` delay).
    pub ready_at: Option<Instant>,
    /// Diagnostic source identifier (e.g. `"innertube:ANDROID_VR"`, `"innertube:IOS_HLS"`, `"yt-dlp"`).
    pub source: Option<String>,
    /// YouTube format itag if known from InnerTube metadata or stream URL.
    pub itag: Option<u32>,
}

/// Asynchronous completion message sent back to `PlayerWorker`.
#[derive(Debug, Clone)]
pub struct ResolveOutcome {
    pub generation: u64,
    pub original_url: String,
    pub mode: MediaMode,
    pub result: Result<ResolvedStream, String>,
    pub elapsed_ms: u64,
}

/// Pluggable backend for extracting direct audio/video stream URLs from track pages.
pub trait ResolveBackend: Send + Sync {
    /// Resolves a batch of URLs for `mode` and invokes `on_resolved` as each track finishes.
    fn resolve_batch(
        &self,
        urls: &[String],
        mode: MediaMode,
        prefer_hls: bool,
        cookie_file: Option<&Path>,
        on_resolved: &mut dyn FnMut(String, ResolvedStream),
    ) -> Result<(), String>;

    /// Updates audio quality preference (`true`: 256 kbps when available; `false`: ~128-160 kbps standard).
    fn set_high_quality(&self, _high_quality: bool) {}

    /// Cancels any active child processes during shutdown.
    fn cancel_all(&self) {}
}

/// Production backend using `yt-dlp --print` with streaming line-by-line output.
pub struct YtDlpBackend {
    yt_dlp_path: Option<PathBuf>,
    js_runtime: String,
    cache_dir: Option<PathBuf>,
    high_quality: AtomicBool,
    active_children: Mutex<HashMap<u64, Child>>,
    next_child_id: AtomicU64,
    rate_limited_until: Mutex<Option<Instant>>,
}

impl YtDlpBackend {
    pub fn new(
        yt_dlp_path: Option<PathBuf>,
        js_runtime: String,
        cache_dir: Option<PathBuf>,
    ) -> Self {
        Self {
            yt_dlp_path,
            js_runtime,
            cache_dir,
            high_quality: AtomicBool::new(true),
            active_children: Mutex::new(HashMap::new()),
            next_child_id: AtomicU64::new(1),
            rate_limited_until: Mutex::new(None),
        }
    }

    fn is_rate_limited(&self) -> bool {
        let mut guard = self
            .rate_limited_until
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(until) = *guard {
            if Instant::now() < until {
                return true;
            }
            *guard = None;
        }
        false
    }

    fn mark_rate_limited(&self) {
        let mut guard = self
            .rate_limited_until
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        *guard = Some(Instant::now() + RATE_LIMIT_COOLDOWN);
    }

    fn select_format_expr(mode: MediaMode, use_hls: bool, high_quality: bool) -> &'static str {
        match (mode, use_hls, high_quality) {
            (MediaMode::Audio, true, true) => {
                "bestaudio[abr>=200][protocol^=http][protocol!*=m3u8]/bestaudio[ext=webm][protocol^=http][protocol!*=m3u8]/bestaudio[ext=m4a][protocol^=http][protocol!*=m3u8]/bestaudio[protocol*=m3u8]/best[ext=mp4]/bestaudio/best"
            }
            (MediaMode::Audio, false, true) => {
                "bestaudio[abr>=200][protocol^=http][protocol!*=m3u8]/bestaudio[ext=webm][protocol^=http][protocol!*=m3u8]/bestaudio[ext=m4a][protocol^=http][protocol!*=m3u8]/bestaudio/best"
            }
            (MediaMode::Audio, true, false) => {
                "bestaudio[abr<=165][ext=webm][protocol^=http][protocol!*=m3u8]/bestaudio[abr<=165][ext=m4a][protocol^=http][protocol!*=m3u8]/bestaudio[abr<=165]/bestaudio[protocol*=m3u8]/best[ext=mp4]/bestaudio/best"
            }
            (MediaMode::Audio, false, false) => {
                "bestaudio[abr<=165][ext=webm][protocol^=http][protocol!*=m3u8]/bestaudio[abr<=165][ext=m4a][protocol^=http][protocol!*=m3u8]/bestaudio[abr<=165]/bestaudio/best"
            }
            (MediaMode::Video, true, _) => {
                "bestvideo[height<=1080][protocol*=m3u8][vcodec!=av01]+bestaudio[protocol*=m3u8]/bestvideo[height<=1080][protocol*=m3u8]+bestaudio[protocol*=m3u8]/best[height<=1080]/best"
            }
            (MediaMode::Video, false, _) => {
                "bestvideo[height<=1080][vcodec!=av01]+bestaudio/bestvideo[height<=1080]+bestaudio/best[height<=1080]/best"
            }
        }
    }
}

impl ResolveBackend for YtDlpBackend {
    fn resolve_batch(
        &self,
        urls: &[String],
        mode: MediaMode,
        prefer_hls: bool,
        cookie_file: Option<&Path>,
        on_resolved: &mut dyn FnMut(String, ResolvedStream),
    ) -> Result<(), String> {
        if urls.is_empty() {
            return Ok(());
        }
        if self.is_rate_limited() {
            return Err("yt-dlp rate-limit cooldown active".to_string());
        }

        // Unauthenticated `tv_samsung` DASH URLs return HTTP 403 to libmpv's ffmpeg TLS stack;
        // HLS (`m3u8`) manifests work reliably with HTTP 200 across both signed-out and retry paths.
        let use_hls = prefer_hls || cookie_file.is_none();
        let format_expr =
            Self::select_format_expr(mode, use_hls, self.high_quality.load(Ordering::Relaxed));

        let exe = self
            .yt_dlp_path
            .as_deref()
            .unwrap_or_else(|| Path::new("yt-dlp"));
        let mut cmd = Command::new(exe);
        cmd.args([
            "--no-playlist",
            "--no-warnings",
            "--no-progress",
            "--ignore-errors",
            "--socket-timeout",
            "15",
            "-f",
            format_expr,
            "--print",
            YT_DLP_PRINT_TEMPLATE,
        ]);

        if let Some(ref dir) = self.cache_dir {
            let ytdlp_cache = dir.join("yt-dlp");
            let _ = std::fs::create_dir_all(&ytdlp_cache);
            cmd.arg("--cache-dir").arg(&ytdlp_cache);
        }

        let js_rt = self.js_runtime.trim();
        if !js_rt.is_empty() {
            cmd.arg("--js-runtimes").arg(js_rt);
        }

        if let Some(cookie_path) = cookie_file {
            // Never log cookie paths or contents.
            cmd.arg("--cookies").arg(cookie_path);
        }

        for url in urls {
            cmd.arg(url);
        }

        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("failed to launch yt-dlp: {e}"))?;

        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "yt-dlp stdout pipe missing".to_string())?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| "yt-dlp stderr pipe missing".to_string())?;

        let child_id = self.next_child_id.fetch_add(1, Ordering::Relaxed);
        {
            let mut active = self
                .active_children
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            active.insert(child_id, child);
        }

        let mut resolved_count = 0usize;
        let stderr_text = thread::scope(|scope| {
            let stderr_handle = scope.spawn(move || {
                let mut text = String::new();
                let mut reader = BufReader::new(stderr);
                let _ = reader.read_to_string(&mut text);
                text
            });

            let reader = BufReader::new(stdout);
            for line_res in reader.lines() {
                match line_res {
                    Ok(line) => {
                        if let Some((id, stream)) =
                            parse_yt_dlp_print_line(&line, current_unix_secs())
                        {
                            resolved_count += 1;
                            on_resolved(id, stream);
                        }
                    }
                    Err(err) => {
                        warn!("error reading yt-dlp stdout: {err}");
                        break;
                    }
                }
            }

            stderr_handle.join().unwrap_or_default()
        });

        let status = {
            let mut active = self
                .active_children
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            active.remove(&child_id)
        }
        .and_then(|mut c| c.wait().ok());

        if detect_rate_limit_or_bot_check(&stderr_text) {
            self.mark_rate_limited();
            return Err("yt-dlp hit rate limit or verification challenge".to_string());
        }

        if resolved_count == 0 {
            let first_err = stderr_text
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .map(str::to_string);
            if let Some(msg) = first_err {
                return Err(format!("yt-dlp returned no stream: {msg}"));
            }
            if let Some(st) = status {
                if !st.success() {
                    return Err(format!("yt-dlp exited with status {st}"));
                }
            }
            return Err("yt-dlp returned no playable stream".to_string());
        }

        Ok(())
    }

    fn set_high_quality(&self, high_quality: bool) {
        self.high_quality.store(high_quality, Ordering::Relaxed);
    }

    fn cancel_all(&self) {
        let mut active = self
            .active_children
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        for child in active.values_mut() {
            let _ = child.kill();
        }
    }
}

/// Primary + fallback [`ResolveBackend`] chain (e.g. direct InnerTube `/player` -> `yt-dlp`).
pub struct ChainedResolveBackend {
    primary: Arc<dyn ResolveBackend>,
    fallback: Arc<dyn ResolveBackend>,
}

impl ChainedResolveBackend {
    pub fn new(primary: Arc<dyn ResolveBackend>, fallback: Arc<dyn ResolveBackend>) -> Self {
        Self { primary, fallback }
    }
}

impl ResolveBackend for ChainedResolveBackend {
    fn resolve_batch(
        &self,
        urls: &[String],
        mode: MediaMode,
        prefer_hls: bool,
        cookie_file: Option<&Path>,
        on_resolved: &mut dyn FnMut(String, ResolvedStream),
    ) -> Result<(), String> {
        if urls.is_empty() {
            return Ok(());
        }
        if prefer_hls {
            return self
                .fallback
                .resolve_batch(urls, mode, true, cookie_file, on_resolved);
        }

        let mut resolved_ids = HashSet::new();
        let primary_res =
            self.primary
                .resolve_batch(urls, mode, false, cookie_file, &mut |id, stream| {
                    resolved_ids.insert(id.clone());
                    on_resolved(id, stream);
                });

        if let Err(ref err) = primary_res {
            if detect_rate_limit_or_bot_check(err) {
                return Err(err.clone());
            }
        }

        let remaining: Vec<String> = urls
            .iter()
            .filter(|url| {
                extract_youtube_video_id(url)
                    .as_ref()
                    .is_none_or(|id| !resolved_ids.contains(id))
            })
            .cloned()
            .collect();

        if remaining.is_empty() {
            return Ok(());
        }

        info!(
            "direct stream backend missed {} track(s); falling back to yt-dlp",
            remaining.len()
        );
        self.fallback
            .resolve_batch(&remaining, mode, false, cookie_file, on_resolved)
    }

    fn set_high_quality(&self, high_quality: bool) {
        self.primary.set_high_quality(high_quality);
        self.fallback.set_high_quality(high_quality);
    }

    fn cancel_all(&self) {
        self.primary.cancel_all();
        self.fallback.cancel_all();
    }
}

#[derive(Debug, Clone)]
struct CacheEntry {
    stream: ResolvedStream,
    last_used: Instant,
}

struct Waiter {
    generation: u64,
    original_url: String,
    mode: MediaMode,
    reply_tx: Sender<ResolveOutcome>,
    started_at: Instant,
}

struct PrefetchState {
    pending: VecDeque<(String, MediaMode)>,
    cookie_file: Option<PathBuf>,
    auth_epoch: u64,
    shutdown: bool,
    enable_prefetch: bool,
}

struct ResolverShared {
    backend: Arc<dyn ResolveBackend>,
    cache: Mutex<HashMap<CacheKey, CacheEntry>>,
    in_flight: Mutex<HashMap<CacheKey, Vec<Waiter>>>,
    prefetch_state: Mutex<PrefetchState>,
    prefetch_cv: Condvar,
    prefetch_min_interval: Duration,
}

impl ResolverShared {
    fn get_cached_by_key(&self, key: &CacheKey) -> Option<ResolvedStream> {
        let now = Instant::now();
        let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        cache.retain(|_, entry| entry.stream.expires_at > now);
        if let Some(entry) = cache.get_mut(key) {
            entry.last_used = now;
            return Some(entry.stream.clone());
        }
        None
    }

    fn is_cached_by_key(&self, key: &CacheKey) -> bool {
        let now = Instant::now();
        let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        cache.retain(|_, entry| entry.stream.expires_at > now);
        cache.contains_key(key)
    }

    fn insert_cache_entry(&self, key: CacheKey, stream: ResolvedStream, auth_epoch: u64) {
        let current_epoch = self
            .prefetch_state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .auth_epoch;
        if auth_epoch != current_epoch {
            return;
        }

        let now = Instant::now();
        if stream.expires_at <= now {
            return;
        }

        let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        cache.retain(|_, entry| entry.stream.expires_at > now);
        if !cache.contains_key(&key) && cache.len() >= MAX_CACHE_ENTRIES {
            if let Some(oldest_key) = cache
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(k, _)| k.clone())
            {
                cache.remove(&oldest_key);
            }
        }
        cache.insert(
            key,
            CacheEntry {
                stream,
                last_used: now,
            },
        );
    }

    fn notify_resolved(&self, key: &CacheKey, stream: &ResolvedStream) {
        let waiters = {
            let mut guard = self.in_flight.lock().unwrap_or_else(|p| p.into_inner());
            guard.remove(key)
        };
        if let Some(list) = waiters {
            for waiter in list {
                let elapsed_ms = waiter.started_at.elapsed().as_millis() as u64;
                let _ = waiter.reply_tx.send(ResolveOutcome {
                    generation: waiter.generation,
                    original_url: waiter.original_url,
                    mode: waiter.mode,
                    result: Ok(stream.clone()),
                    elapsed_ms,
                });
            }
        }
    }

    fn notify_failed(&self, key: &CacheKey, err_msg: &str) {
        let waiters = {
            let mut guard = self.in_flight.lock().unwrap_or_else(|p| p.into_inner());
            guard.remove(key)
        };
        if let Some(list) = waiters {
            for waiter in list {
                let elapsed_ms = waiter.started_at.elapsed().as_millis() as u64;
                let _ = waiter.reply_tx.send(ResolveOutcome {
                    generation: waiter.generation,
                    original_url: waiter.original_url,
                    mode: waiter.mode,
                    result: Err(err_msg.to_string()),
                    elapsed_ms,
                });
            }
        }
    }
}

/// Two-lane asynchronous stream URL resolver (urgent playback + low-priority background prefetch).
pub struct StreamResolver {
    shared: Arc<ResolverShared>,
    prefetch_thread: Option<JoinHandle<()>>,
}

impl StreamResolver {
    /// Creates a production resolver backed by [`YtDlpBackend`] and spawns the sleeping prefetch thread.
    pub fn new(
        yt_dlp_path: Option<PathBuf>,
        js_runtime: String,
        cache_dir: Option<PathBuf>,
        cookie_file: Option<PathBuf>,
        enable_prefetch: bool,
    ) -> Self {
        let backend = Arc::new(YtDlpBackend::new(yt_dlp_path, js_runtime, cache_dir));
        Self::with_backend(
            backend,
            cookie_file,
            enable_prefetch,
            DEFAULT_PREFETCH_INTERVAL,
        )
    }

    /// Creates a resolver with an injectable [`ResolveBackend`] and prefetch cadence.
    pub fn with_backend(
        backend: Arc<dyn ResolveBackend>,
        cookie_file: Option<PathBuf>,
        enable_prefetch: bool,
        prefetch_min_interval: Duration,
    ) -> Self {
        let shared = Arc::new(ResolverShared {
            backend,
            cache: Mutex::new(HashMap::new()),
            in_flight: Mutex::new(HashMap::new()),
            prefetch_state: Mutex::new(PrefetchState {
                pending: VecDeque::new(),
                cookie_file,
                auth_epoch: 0,
                shutdown: false,
                enable_prefetch,
            }),
            prefetch_cv: Condvar::new(),
            prefetch_min_interval,
        });

        let worker_shared = Arc::clone(&shared);
        let prefetch_thread = thread::Builder::new()
            .name("yourust-prefetch".to_string())
            .spawn(move || run_prefetch_worker(worker_shared))
            .ok();

        Self {
            shared,
            prefetch_thread,
        }
    }

    /// Returns a fresh cached stream URL for `(url, mode)` if present and unexpired.
    pub fn get_cached(&self, url: &str, mode: MediaMode) -> Option<ResolvedStream> {
        let id = extract_youtube_video_id(url)?;
        self.shared.get_cached_by_key(&(id, mode))
    }

    /// Evicts any cached stream for `(url, mode)`.
    pub fn invalidate(&self, url: &str, mode: MediaMode) {
        let Some(id) = extract_youtube_video_id(url) else {
            return;
        };
        let mut cache = self.shared.cache.lock().unwrap_or_else(|p| p.into_inner());
        cache.remove(&(id, mode));
    }

    /// Updates the cookie file used by `yt-dlp`, invalidates cached streams, and clears queued prefetch items.
    pub fn set_cookie_file(&self, cookie_file: Option<PathBuf>) {
        {
            let mut st = self
                .shared
                .prefetch_state
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            st.cookie_file = cookie_file;
            st.auth_epoch = st.auth_epoch.saturating_add(1);
            st.pending.clear();
        }
        {
            let mut cache = self.shared.cache.lock().unwrap_or_else(|p| p.into_inner());
            cache.clear();
        }
    }

    /// Updates the audio quality preference (`true`: 256 kbps when available; `false`: ~128 kbps),
    /// invalidates cached streams, and clears queued prefetch items so the next track uses the new setting.
    pub fn set_high_quality(&self, high_quality: bool) {
        self.shared.backend.set_high_quality(high_quality);
        {
            let mut st = self
                .shared
                .prefetch_state
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            st.auth_epoch = st.auth_epoch.saturating_add(1);
            st.pending.clear();
        }
        {
            let mut cache = self.shared.cache.lock().unwrap_or_else(|p| p.into_inner());
            cache.clear();
        }
    }

    /// Resolves `url` asynchronously for `mode` and delivers [`ResolveOutcome`] over `reply_tx`.
    /// Cache hits respond immediately without spawning a worker thread.
    pub fn resolve_async(
        &self,
        generation: u64,
        url: String,
        mode: MediaMode,
        prefer_hls: bool,
        reply_tx: Sender<ResolveOutcome>,
    ) {
        let Some(video_id) = extract_youtube_video_id(&url) else {
            let _ = reply_tx.send(ResolveOutcome {
                generation,
                original_url: url,
                mode,
                result: Err("URL does not require stream resolution".to_string()),
                elapsed_ms: 0,
            });
            return;
        };

        let key = (video_id.clone(), mode);
        if let Some(cached) = self.shared.get_cached_by_key(&key) {
            let _ = reply_tx.send(ResolveOutcome {
                generation,
                original_url: url,
                mode,
                result: Ok(cached),
                elapsed_ms: 0,
            });
            return;
        }

        let (cookie_file, auth_epoch) = {
            let st = self
                .shared
                .prefetch_state
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            (st.cookie_file.clone(), st.auth_epoch)
        };

        let waiter = Waiter {
            generation,
            original_url: url.clone(),
            mode,
            reply_tx,
            started_at: Instant::now(),
        };

        let should_spawn = {
            let mut in_flight = self
                .shared
                .in_flight
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            match in_flight.get_mut(&key) {
                Some(waiters) => {
                    waiters.push(waiter);
                    false
                }
                None => {
                    in_flight.insert(key.clone(), vec![waiter]);
                    true
                }
            }
        };

        if !should_spawn {
            debug!("deduplicated urgent stream resolve for {video_id} ({mode:?})");
            return;
        }

        let shared = Arc::clone(&self.shared);
        let thread_video_id = video_id.clone();
        let spawn_res = thread::Builder::new()
            .name("yourust-resolve-urgent".to_string())
            .spawn(move || {
                let mut resolved_target = false;
                let mut fallback_stream: Option<ResolvedStream> = None;
                let batch_res = shared.backend.resolve_batch(
                    std::slice::from_ref(&url),
                    mode,
                    prefer_hls,
                    cookie_file.as_deref(),
                    &mut |resolved_id, mut stream| {
                        stamp_ready_at(&mut stream);
                        let resolved_key = if resolved_id == thread_video_id {
                            resolved_target = true;
                            (resolved_id, mode)
                        } else {
                            fallback_stream = Some(stream.clone());
                            (resolved_id, mode)
                        };
                        shared.insert_cache_entry(resolved_key.clone(), stream.clone(), auth_epoch);
                        shared.notify_resolved(&resolved_key, &stream);
                    },
                );

                if !resolved_target {
                    let target_key = (thread_video_id, mode);
                    if let Some(stream) = fallback_stream {
                        shared.insert_cache_entry(target_key.clone(), stream.clone(), auth_epoch);
                        shared.notify_resolved(&target_key, &stream);
                    } else {
                        let msg = match batch_res {
                            Ok(()) => {
                                "yt-dlp did not return a stream for requested track".to_string()
                            }
                            Err(err) => err,
                        };
                        shared.notify_failed(&target_key, &msg);
                    }
                }
            });

        if let Err(err) = spawn_res {
            self.shared
                .notify_failed(&key, &format!("failed to spawn resolver thread: {err}"));
        }
    }

    /// Schedules YouTube URLs for background batch resolution in `mode`.
    /// `high_priority = true` inserts queue-next tracks at the front; browsing lists go to the back.
    pub fn prefetch_urls(&self, urls: Vec<String>, mode: MediaMode, high_priority: bool) {
        if urls.is_empty() {
            return;
        }
        {
            let enabled = self
                .shared
                .prefetch_state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .enable_prefetch;
            if !enabled {
                return;
            }
        }

        let mut seen_input = HashSet::new();
        let mut filtered: Vec<(String, String)> = Vec::new();
        for url in urls {
            let Some(id) = extract_youtube_video_id(&url) else {
                continue;
            };
            if !seen_input.insert(id.clone()) {
                continue;
            }
            let key = (id.clone(), mode);
            if self.shared.is_cached_by_key(&key) {
                continue;
            }
            let already_active = {
                let in_flight = self
                    .shared
                    .in_flight
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                in_flight.contains_key(&key)
            };
            if already_active {
                continue;
            }
            filtered.push((id, url));
        }

        if filtered.is_empty() {
            return;
        }

        let mut st = self
            .shared
            .prefetch_state
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if st.shutdown || !st.enable_prefetch {
            return;
        }

        let existing_keys: HashSet<CacheKey> = st
            .pending
            .iter()
            .filter_map(|(u, m)| extract_youtube_video_id(u).map(|id| (id, *m)))
            .collect();

        if high_priority {
            for (id, url) in filtered.into_iter().rev() {
                if !existing_keys.contains(&(id, mode)) {
                    st.pending.push_front((url, mode));
                }
            }
            while st.pending.len() > MAX_PREFETCH_PENDING {
                st.pending.pop_back();
            }
        } else {
            for (id, url) in filtered {
                if !existing_keys.contains(&(id, mode)) {
                    st.pending.push_back((url, mode));
                }
            }
            while st.pending.len() > MAX_PREFETCH_PENDING {
                st.pending.pop_front();
            }
        }

        if !st.pending.is_empty() {
            self.shared.prefetch_cv.notify_one();
        }
    }

    /// Signals shutdown, cancels active child processes, and joins the prefetch thread.
    pub fn shutdown(&mut self) {
        {
            let mut st = self
                .shared
                .prefetch_state
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            st.shutdown = true;
            st.pending.clear();
            self.shared.prefetch_cv.notify_all();
        }
        self.shared.backend.cancel_all();
        if let Some(handle) = self.prefetch_thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for StreamResolver {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn run_prefetch_worker(shared: Arc<ResolverShared>) {
    let mut last_batch_at: Option<Instant> = None;

    loop {
        let (batch_urls, batch_mode, cookie_file, auth_epoch) = {
            let mut st = shared
                .prefetch_state
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            loop {
                if st.shutdown {
                    return;
                }
                if !st.pending.is_empty() {
                    break;
                }
                st = shared
                    .prefetch_cv
                    .wait(st)
                    .unwrap_or_else(|p| p.into_inner());
            }

            let Some((first_url, mode)) = st.pending.pop_front() else {
                continue;
            };
            let mut urls = Vec::with_capacity(MAX_PREFETCH_BATCH);
            urls.push(first_url);
            while urls.len() < MAX_PREFETCH_BATCH {
                if st.pending.front().is_some_and(|(_, m)| *m == mode) {
                    if let Some((u, _)) = st.pending.pop_front() {
                        urls.push(u);
                    }
                } else {
                    break;
                }
            }
            (urls, mode, st.cookie_file.clone(), st.auth_epoch)
        };

        if let Some(prev) = last_batch_at {
            let elapsed = prev.elapsed();
            if elapsed < shared.prefetch_min_interval {
                let wait = shared.prefetch_min_interval - elapsed;
                let mut st = shared
                    .prefetch_state
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                if !st.shutdown {
                    let (new_st, _) = shared
                        .prefetch_cv
                        .wait_timeout(st, wait)
                        .unwrap_or_else(|p| p.into_inner());
                    st = new_st;
                }
                if st.shutdown {
                    return;
                }
            }
        }

        let mut claim_urls = Vec::new();
        let mut claimed_ids = HashSet::new();
        {
            let mut in_flight = shared.in_flight.lock().unwrap_or_else(|p| p.into_inner());
            for url in batch_urls {
                let Some(id) = extract_youtube_video_id(&url) else {
                    continue;
                };
                let key = (id.clone(), batch_mode);
                if shared.is_cached_by_key(&key) || in_flight.contains_key(&key) {
                    continue;
                }
                in_flight.insert(key, Vec::new());
                claimed_ids.insert(id);
                claim_urls.push(url);
            }
        }

        if claim_urls.is_empty() {
            continue;
        }

        last_batch_at = Some(Instant::now());
        let batch_started = Instant::now();
        let count = claim_urls.len();
        let claimed_ref = &claimed_ids;
        let resolved_ids = Mutex::new(HashSet::new());

        let batch_res = shared.backend.resolve_batch(
            &claim_urls,
            batch_mode,
            false,
            cookie_file.as_deref(),
            &mut |resolved_id, mut stream| {
                stamp_ready_at(&mut stream);
                if claimed_ref.contains(&resolved_id) {
                    let mut done = resolved_ids.lock().unwrap_or_else(|p| p.into_inner());
                    done.insert(resolved_id.clone());
                }
                let key = (resolved_id, batch_mode);
                shared.insert_cache_entry(key.clone(), stream.clone(), auth_epoch);
                shared.notify_resolved(&key, &stream);
            },
        );

        let finished = resolved_ids.into_inner().unwrap_or_else(|p| p.into_inner());
        let err_msg = match &batch_res {
            Ok(()) => "prefetch did not return track stream",
            Err(err) => err.as_str(),
        };
        for id in claimed_ids {
            if !finished.contains(&id) {
                shared.notify_failed(&(id, batch_mode), err_msg);
            }
        }

        debug!(
            "stream prefetch batch finished ({batch_mode:?}): requested={count}, resolved={}, elapsed_ms={}",
            finished.len(),
            batch_started.elapsed().as_millis()
        );
        if let Err(err) = batch_res {
            info!("background stream prefetch ended with notice: {err}");
        }
    }
}

/// Extracts a YouTube video ID from `music.youtube.com`, `youtube.com`, or `youtu.be` watch URLs.
pub fn extract_youtube_video_id(url: &str) -> Option<String> {
    let trimmed = url.trim();
    let rest = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))?;
    let (host_port, path_and_query) = rest.split_once('/')?;
    let host = host_port
        .split(':')
        .next()
        .unwrap_or(host_port)
        .to_ascii_lowercase();

    match host.as_str() {
        "youtu.be" => {
            let segment = path_and_query.split(['?', '&', '#']).next()?;
            is_valid_video_id(segment).then(|| segment.to_string())
        }
        "music.youtube.com" | "www.youtube.com" | "youtube.com" | "m.youtube.com" => {
            let (_, query) = path_and_query.split_once('?')?;
            let path = path_and_query.split('?').next().unwrap_or("");
            if !path.eq_ignore_ascii_case("watch") {
                return None;
            }
            let query_no_frag = query.split('#').next().unwrap_or(query);
            for pair in query_no_frag.split('&') {
                if let Some(val) = pair.strip_prefix("v=") {
                    if is_valid_video_id(val) {
                        return Some(val.to_string());
                    }
                }
            }
            None
        }
        _ => None,
    }
}

/// Returns `true` when `url` is a YouTube/YouTube Music watch URL needing `yt-dlp` stream extraction.
pub fn needs_stream_resolution(url: &str) -> bool {
    extract_youtube_video_id(url).is_some()
}

fn is_valid_video_id(id: &str) -> bool {
    let len = id.len();
    (6..=32).contains(&len)
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Returns `true` when `url` carries YouTube's `epbp=1` query param or `/epbp/1` path segment.
/// Direct `VISIONOS` / `IOS_PRODUCER` URLs serve HTTP 206 immediately at T=0s, so no delay is needed.
pub fn url_has_epbp_delay(url: &str) -> bool {
    if let Some((_, query)) = url.split_once('?') {
        let query_no_frag = query.split('#').next().unwrap_or(query);
        let mut has_epbp = false;
        let mut instant_client = false;
        for pair in query_no_frag.split('&') {
            if pair.eq_ignore_ascii_case("epbp=1") {
                has_epbp = true;
            } else if pair.eq_ignore_ascii_case("c=VISIONOS")
                || pair.eq_ignore_ascii_case("c=IOS_PRODUCER")
            {
                instant_client = true;
            }
        }
        if has_epbp && !instant_client {
            return true;
        }
    }
    let path_only = url.split(['?', '#']).next().unwrap_or(url);
    let mut segments = path_only.split('/');
    while let Some(seg) = segments.next() {
        if seg.eq_ignore_ascii_case("epbp") && segments.next() == Some("1") {
            return true;
        }
    }
    false
}

/// Returns the required server-side activation wait when either URL carries `epbp=1`.
pub fn stream_activation_delay(stream_url: &str, audio_url: Option<&str>) -> Option<Duration> {
    if url_has_epbp_delay(stream_url) || audio_url.is_some_and(url_has_epbp_delay) {
        Some(EPBP_ACTIVATION_DELAY)
    } else {
        None
    }
}

pub(crate) fn select_video_only_format_expr(max_height: u32) -> String {
    let cap_h = if max_height == 0 {
        720
    } else {
        max_height.clamp(144, 1080)
    };
    format!(
        "bestvideo[height<={cap_h}][vcodec!=av01][protocol^=http][protocol!*=m3u8]/bestvideo[height<={cap_h}][protocol^=http][protocol!*=m3u8]/best[height<={cap_h}][protocol^=http][protocol!*=m3u8]/bestvideo[height<={cap_h}]/best[height<={cap_h}]/best"
    )
}

/// Resolves a direct video stream for `video_id` via `yt-dlp --print`, preferring non-AV1 HTTPS.
pub fn resolve_video_only_via_yt_dlp(
    video_id: &str,
    max_height: u32,
    yt_dlp_path: Option<&Path>,
    js_runtime: &str,
    cache_dir: Option<&Path>,
    cookie_file: Option<&Path>,
) -> Result<ResolvedStream, String> {
    let trimmed = video_id.trim();
    if trimmed.is_empty() {
        return Err("video id cannot be empty".to_string());
    }
    let format_expr = select_video_only_format_expr(max_height);
    let watch_url = format!("https://www.youtube.com/watch?v={trimmed}");
    let exe = yt_dlp_path.unwrap_or_else(|| Path::new("yt-dlp"));
    let mut cmd = Command::new(exe);
    cmd.args([
        "--no-playlist",
        "--no-warnings",
        "--no-progress",
        "--socket-timeout",
        "15",
        "-f",
        format_expr.as_str(),
        "--print",
        YT_DLP_PRINT_TEMPLATE,
    ]);

    if let Some(dir) = cache_dir {
        let ytdlp_cache = dir.join("yt-dlp");
        let _ = std::fs::create_dir_all(&ytdlp_cache);
        cmd.arg("--cache-dir").arg(&ytdlp_cache);
    }

    let js_rt = js_runtime.trim();
    if !js_rt.is_empty() {
        cmd.arg("--js-runtimes").arg(js_rt);
    }

    if let Some(cookie_path) = cookie_file {
        // Never log cookie paths or contents.
        cmd.arg("--cookies").arg(cookie_path);
    }

    cmd.arg(&watch_url)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let output = cmd
        .output()
        .map_err(|e| format!("failed to launch yt-dlp: {e}"))?;
    let stdout_text = String::from_utf8_lossy(&output.stdout);
    let stderr_text = String::from_utf8_lossy(&output.stderr);

    if detect_rate_limit_or_bot_check(&stderr_text) {
        return Err("yt-dlp hit rate limit or verification challenge".to_string());
    }

    let now_unix = current_unix_secs();
    for line in stdout_text.lines() {
        if let Some((_, stream)) = parse_yt_dlp_print_line(line, now_unix) {
            return Ok(stream);
        }
    }

    let first_err = stderr_text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(str::to_string);
    Err(first_err.unwrap_or_else(|| "yt-dlp returned no playable video stream".to_string()))
}

fn stamp_ready_at(stream: &mut ResolvedStream) {
    if stream.ready_at.is_none() {
        if let Some(delay) =
            stream_activation_delay(&stream.stream_url, stream.audio_url.as_deref())
        {
            stream.ready_at = Some(Instant::now() + delay);
        }
    }
}

/// Extracts YouTube format `itag` from a query parameter (`?itag=251`) or HLS path (`/itag/251/`).
pub fn extract_stream_itag(stream_url: &str) -> Option<u32> {
    if let Some((_, query)) = stream_url.split_once('?') {
        let query_no_frag = query.split('#').next().unwrap_or(query);
        for pair in query_no_frag.split('&') {
            if let Some(raw_itag) = pair.strip_prefix("itag=") {
                if let Ok(itag) = raw_itag.parse::<u32>() {
                    return Some(itag);
                }
            }
        }
    }

    let path_only = stream_url.split(['?', '#']).next().unwrap_or(stream_url);
    let mut segments = path_only.split('/');
    while let Some(seg) = segments.next() {
        if seg.eq_ignore_ascii_case("itag") {
            if let Some(next_seg) = segments.next() {
                if let Ok(itag) = next_seg.parse::<u32>() {
                    return Some(itag);
                }
            }
        }
    }
    None
}

/// Parses `expire=<unix>` (query parameter) or `/expire/<unix>/` (HLS manifest path) and returns a safe TTL.
pub fn parse_stream_ttl(stream_url: &str, now_unix_secs: u64) -> Duration {
    if let Some((_, query)) = stream_url.split_once('?') {
        let query_no_frag = query.split('#').next().unwrap_or(query);
        for pair in query_no_frag.split('&') {
            if let Some(raw_exp) = pair.strip_prefix("expire=") {
                if let Ok(exp_secs) = raw_exp.parse::<u64>() {
                    return clamp_stream_ttl(exp_secs, now_unix_secs);
                }
            }
        }
    }

    let path_only = stream_url.split(['?', '#']).next().unwrap_or(stream_url);
    let mut segments = path_only.split('/');
    while let Some(seg) = segments.next() {
        if seg.eq_ignore_ascii_case("expire") {
            if let Some(next_seg) = segments.next() {
                if let Ok(exp_secs) = next_seg.parse::<u64>() {
                    return clamp_stream_ttl(exp_secs, now_unix_secs);
                }
            }
        }
    }

    DEFAULT_STREAM_TTL
}

fn clamp_stream_ttl(exp_secs: u64, now_unix_secs: u64) -> Duration {
    let remaining = exp_secs.saturating_sub(now_unix_secs);
    let safe_secs = remaining
        .saturating_sub(TTL_SAFETY_MARGIN_SECS)
        .clamp(MIN_STREAM_TTL_SECS, MAX_STREAM_TTL_SECS);
    Duration::from_secs(safe_secs)
}

fn extract_user_agent(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if is_blank_yt_dlp_field(trimmed) {
        return None;
    }
    if !trimmed.starts_with('{') {
        return Some(trimmed.to_string());
    }

    let lower = trimmed.to_ascii_lowercase();
    let idx = lower.find("\"user-agent\"")?;
    let after_key = &trimmed[idx + "\"user-agent\"".len()..];
    let colon_idx = after_key.find(':')?;
    let after_colon = after_key[colon_idx + 1..].trim_start();
    let rest = after_colon.strip_prefix('"')?;

    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(escaped) = chars.next() {
                out.push(escaped);
            }
        } else if ch == '"' {
            let clean = out.trim();
            return (!clean.is_empty()).then(|| clean.to_string());
        } else {
            out.push(ch);
        }
    }
    None
}

/// Parses one `yt-dlp --print` line (either 6-column dual-stream template or legacy 4-column template).
pub fn parse_yt_dlp_print_line(line: &str, now_unix_secs: u64) -> Option<(String, ResolvedStream)> {
    let clean = line.trim_end_matches(&['\r', '\n'][..]);
    let cols: Vec<&str> = clean.split('\t').collect();

    let (raw_id, raw_dur, raw_ua, stream_url, audio_url) = if cols.len() == 4 {
        let url = cols[3].trim();
        if is_blank_yt_dlp_field(url) {
            return None;
        }
        (
            cols[0].trim(),
            cols[1].trim(),
            cols[2].trim(),
            url.to_string(),
            None,
        )
    } else if cols.len() >= 6 {
        let req0 = cols[3].trim();
        let req1 = cols[4].trim();
        let fallback_url = cols[5].trim();
        if !is_blank_yt_dlp_field(req0) && !is_blank_yt_dlp_field(req1) {
            (
                cols[0].trim(),
                cols[1].trim(),
                cols[2].trim(),
                req0.to_string(),
                Some(req1.to_string()),
            )
        } else if !is_blank_yt_dlp_field(req0) {
            (
                cols[0].trim(),
                cols[1].trim(),
                cols[2].trim(),
                req0.to_string(),
                None,
            )
        } else if !is_blank_yt_dlp_field(fallback_url) {
            (
                cols[0].trim(),
                cols[1].trim(),
                cols[2].trim(),
                fallback_url.to_string(),
                None,
            )
        } else {
            return None;
        }
    } else {
        return None;
    };

    if is_blank_yt_dlp_field(raw_id) {
        return None;
    }

    let duration_secs = if is_blank_yt_dlp_field(raw_dur) {
        None
    } else {
        raw_dur
            .parse::<f64>()
            .ok()
            .filter(|d| d.is_finite() && *d > 0.0)
    };

    let user_agent = extract_user_agent(raw_ua);
    let main_ttl = parse_stream_ttl(&stream_url, now_unix_secs);
    let ttl = match audio_url.as_deref() {
        Some(a) => main_ttl.min(parse_stream_ttl(a, now_unix_secs)),
        None => main_ttl,
    };
    let now = Instant::now();
    let ready_at = stream_activation_delay(&stream_url, audio_url.as_deref()).map(|d| now + d);

    let itag = extract_stream_itag(audio_url.as_deref().unwrap_or(&stream_url));
    let stream = ResolvedStream {
        stream_url,
        audio_url,
        user_agent,
        duration_secs,
        expires_at: now + ttl,
        ready_at,
        source: Some("yt-dlp".to_string()),
        itag,
    };
    Some((raw_id.to_string(), stream))
}

fn is_blank_yt_dlp_field(field: &str) -> bool {
    field.is_empty() || field.eq_ignore_ascii_case("NA") || field.eq_ignore_ascii_case("None")
}

/// Detects HTTP 429 or bot/CAPTCHA verification messages in `yt-dlp` stderr or backend errors.
pub fn detect_rate_limit_or_bot_check(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("429")
        || lower.contains("too many requests")
        || lower.contains("rate limited")
        || lower.contains("captcha")
        || lower.contains("not a bot")
        || lower.contains("challenge")
}

fn current_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    struct MockBackend {
        calls: Mutex<Vec<(MediaMode, Vec<String>)>>,
        delay: Duration,
    }

    impl MockBackend {
        fn new(delay: Duration) -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
                delay,
            }
        }

        fn call_count(&self) -> usize {
            self.calls.lock().unwrap_or_else(|p| p.into_inner()).len()
        }
    }

    impl ResolveBackend for MockBackend {
        fn resolve_batch(
            &self,
            urls: &[String],
            mode: MediaMode,
            _prefer_hls: bool,
            _cookie_file: Option<&Path>,
            on_resolved: &mut dyn FnMut(String, ResolvedStream),
        ) -> Result<(), String> {
            self.calls
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push((mode, urls.to_vec()));
            if !self.delay.is_zero() {
                thread::sleep(self.delay);
            }
            for url in urls {
                if let Some(id) = extract_youtube_video_id(url) {
                    let (stream_url, audio_url) = match mode {
                        MediaMode::Audio => (
                            format!("https://rr1.googlevideo.com/videoplayback?mode=audio&id={id}"),
                            None,
                        ),
                        MediaMode::Video => (
                            format!("https://rr1.googlevideo.com/videoplayback?mode=video&id={id}"),
                            Some(format!(
                                "https://rr1.googlevideo.com/videoplayback?mode=v_audio&id={id}"
                            )),
                        ),
                    };
                    on_resolved(
                        id,
                        ResolvedStream {
                            stream_url,
                            audio_url,
                            user_agent: Some("MockAgent/1.0".to_string()),
                            duration_secs: Some(215.0),
                            expires_at: Instant::now() + Duration::from_secs(3600),
                            ready_at: None,
                            source: Some("mock".to_string()),
                            itag: None,
                        },
                    );
                }
            }
            Ok(())
        }
    }

    #[test]
    fn extracts_youtube_ids_and_detects_direct_urls() {
        assert_eq!(
            extract_youtube_video_id("https://music.youtube.com/watch?v=dQw4w9WgXcQ&list=RD"),
            Some("dQw4w9WgXcQ".to_string())
        );
        assert_eq!(
            extract_youtube_video_id("https://youtu.be/HOxWN893k9k?si=abc"),
            Some("HOxWN893k9k".to_string())
        );
        assert!(needs_stream_resolution(
            "https://www.youtube.com/watch?v=abcdef12345"
        ));
        assert!(!needs_stream_resolution(
            "https://rr3---sn.googlevideo.com/videoplayback?expire=123456"
        ));
        assert!(!needs_stream_resolution(r"C:\music\song.wav"));
    }

    #[test]
    fn parses_stream_ttl_query_and_hls_path_formats() {
        let now = 1_700_000_000;
        let ttl = parse_stream_ttl(
            "https://rr1.googlevideo.com/videoplayback?itag=251&expire=1700003600",
            now,
        );
        assert_eq!(ttl, Duration::from_secs(3300));

        let hls_ttl = parse_stream_ttl(
            "https://manifest.googlevideo.com/api/manifest/hls_playlist/expire/1700002400/id/abc/playlist/index.m3u8",
            now,
        );
        assert_eq!(hls_ttl, Duration::from_secs(2100));

        let clamped_low = parse_stream_ttl(
            "https://rr1.googlevideo.com/videoplayback?expire=1700000100",
            now,
        );
        assert_eq!(clamped_low, Duration::from_secs(60));

        let fallback = parse_stream_ttl("https://rr1.googlevideo.com/videoplayback?itag=251", now);
        assert_eq!(fallback, Duration::from_secs(2700));
    }

    #[test]
    fn parses_yt_dlp_print_lines_and_handles_na_fields() {
        let line = "HOxWN893k9k\t254.2\tNA\thttps://rr2.googlevideo.com/videoplayback?expire=1700003600\r\n";
        let (id, stream) = parse_yt_dlp_print_line(line, 1_700_000_000).expect("valid print line");
        assert_eq!(id, "HOxWN893k9k");
        assert_eq!(stream.duration_secs, Some(254.2));
        assert_eq!(stream.user_agent, None);
        assert_eq!(stream.audio_url, None);
        assert!(stream
            .stream_url
            .starts_with("https://rr2.googlevideo.com/videoplayback"));

        let empty = "HOxWN893k9k\tNA\tNA\tNA\tNA\tNA";
        assert!(parse_yt_dlp_print_line(empty, 1_700_000_000).is_none());
    }

    #[test]
    fn parses_six_column_dual_stream_video_and_audio_line() {
        let json_headers = r#"{"User-Agent": "Mozilla/5.0 Chrome/157.0", "Accept": "*/*"}"#;
        let line = format!(
            "HOxWN893k9k\t254\t{json_headers}\thttps://manifest.googlevideo.com/video/expire/1700001800/index.m3u8\thttps://manifest.googlevideo.com/audio/expire/1700003600/index.m3u8\tNA\n"
        );
        let (id, stream) =
            parse_yt_dlp_print_line(&line, 1_700_000_000).expect("valid 6-column dual stream");
        assert_eq!(id, "HOxWN893k9k");
        assert_eq!(
            stream.user_agent.as_deref(),
            Some("Mozilla/5.0 Chrome/157.0")
        );
        assert!(stream.stream_url.contains("/video/"));
        assert_eq!(
            stream.audio_url.as_deref(),
            Some("https://manifest.googlevideo.com/audio/expire/1700003600/index.m3u8")
        );
    }

    #[test]
    fn deduplicates_in_flight_requests_and_caches_with_cookie_invalidation() {
        let backend = Arc::new(MockBackend::new(Duration::from_millis(60)));
        let mut resolver = StreamResolver::with_backend(
            Arc::clone(&backend) as Arc<dyn ResolveBackend>,
            None,
            true,
            Duration::from_millis(10),
        );

        let url = "https://music.youtube.com/watch?v=TRACK123456".to_string();
        let (tx, rx) = mpsc::channel();
        resolver.resolve_async(1, url.clone(), MediaMode::Audio, false, tx.clone());
        resolver.resolve_async(2, url.clone(), MediaMode::Audio, false, tx.clone());

        let first = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("first outcome");
        let second = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("second outcome");
        assert!(first.result.is_ok());
        assert!(second.result.is_ok());
        assert_eq!(backend.call_count(), 1);

        // Cache hit does not hit backend again.
        resolver.resolve_async(3, url.clone(), MediaMode::Audio, false, tx);
        let third = rx
            .recv_timeout(Duration::from_millis(200))
            .expect("cached outcome");
        assert!(third.result.is_ok());
        assert_eq!(third.elapsed_ms, 0);
        assert_eq!(backend.call_count(), 1);

        // Changing cookies invalidates cache.
        resolver.set_cookie_file(Some(PathBuf::from("new_cookie.txt")));
        assert!(resolver.get_cached(&url, MediaMode::Audio).is_none());
        resolver.shutdown();
    }

    #[test]
    fn caches_audio_and_video_modes_independently_for_same_track() {
        let backend = Arc::new(MockBackend::new(Duration::ZERO));
        let mut resolver = StreamResolver::with_backend(
            Arc::clone(&backend) as Arc<dyn ResolveBackend>,
            None,
            false,
            Duration::from_millis(10),
        );

        let url = "https://music.youtube.com/watch?v=MODE_SPLIT1".to_string();
        let (tx, rx) = mpsc::channel();
        resolver.resolve_async(1, url.clone(), MediaMode::Audio, false, tx.clone());
        let a_res = rx.recv_timeout(Duration::from_secs(2)).expect("audio out");
        assert_eq!(a_res.mode, MediaMode::Audio);
        let audio_stream = a_res.result.expect("audio stream");
        assert!(audio_stream.audio_url.is_none());

        resolver.resolve_async(2, url.clone(), MediaMode::Video, false, tx);
        let v_res = rx.recv_timeout(Duration::from_secs(2)).expect("video out");
        assert_eq!(v_res.mode, MediaMode::Video);
        let video_stream = v_res.result.expect("video stream");
        assert!(video_stream.audio_url.is_some());
        assert_ne!(audio_stream.stream_url, video_stream.stream_url);
        assert_eq!(backend.call_count(), 2);

        assert!(resolver.get_cached(&url, MediaMode::Audio).is_some());
        assert!(resolver.get_cached(&url, MediaMode::Video).is_some());
        resolver.invalidate(&url, MediaMode::Video);
        assert!(resolver.get_cached(&url, MediaMode::Audio).is_some());
        assert!(resolver.get_cached(&url, MediaMode::Video).is_none());
        resolver.shutdown();
    }

    #[test]
    fn evicts_oldest_cache_entry_beyond_limit() {
        let backend = Arc::new(MockBackend::new(Duration::ZERO));
        let mut resolver =
            StreamResolver::with_backend(backend, None, false, Duration::from_millis(10));
        let now = Instant::now();
        for i in 0..=(MAX_CACHE_ENTRIES + 5) {
            let id = format!("VID_{i:04}_AA");
            resolver.shared.insert_cache_entry(
                (id, MediaMode::Audio),
                ResolvedStream {
                    stream_url: format!("https://example.com/{i}"),
                    audio_url: None,
                    user_agent: None,
                    duration_secs: None,
                    expires_at: now + Duration::from_secs(600),
                    ready_at: None,
                    source: Some("mock".to_string()),
                    itag: None,
                },
                0,
            );
            if i == 0 {
                // Ensure VID_0000_AA has the earliest `last_used` timestamp.
                thread::sleep(Duration::from_millis(2));
            }
        }
        let cache_len = resolver
            .shared
            .cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .len();
        assert_eq!(cache_len, MAX_CACHE_ENTRIES);
        assert!(resolver
            .get_cached(
                "https://music.youtube.com/watch?v=VID_0000_AA",
                MediaMode::Audio
            )
            .is_none());
        resolver.shutdown();
    }

    #[test]
    fn batches_prefetch_urls_into_background_worker() {
        let backend = Arc::new(MockBackend::new(Duration::ZERO));
        let mut resolver = StreamResolver::with_backend(
            Arc::clone(&backend) as Arc<dyn ResolveBackend>,
            None,
            true,
            Duration::from_millis(5),
        );

        let u1 = "https://music.youtube.com/watch?v=PREFETCH_11".to_string();
        let u2 = "https://music.youtube.com/watch?v=PREFETCH_22".to_string();
        let u3 = "https://music.youtube.com/watch?v=PREFETCH_33".to_string();
        resolver.prefetch_urls(
            vec![u1.clone(), u2.clone(), u3.clone()],
            MediaMode::Audio,
            true,
        );

        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if resolver.get_cached(&u1, MediaMode::Audio).is_some()
                && resolver.get_cached(&u2, MediaMode::Audio).is_some()
                && resolver.get_cached(&u3, MediaMode::Audio).is_some()
            {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }

        assert!(resolver.get_cached(&u1, MediaMode::Audio).is_some());
        assert!(resolver.get_cached(&u2, MediaMode::Audio).is_some());
        assert!(resolver.get_cached(&u3, MediaMode::Audio).is_some());
        assert_eq!(backend.call_count(), 1);
        resolver.shutdown();
    }

    struct SelectiveBackend {
        name: &'static str,
        resolved_ids: HashSet<&'static str>,
        forced_err: Option<&'static str>,
        calls: Mutex<Vec<(MediaMode, bool, Vec<String>)>>,
    }

    impl SelectiveBackend {
        fn new(
            name: &'static str,
            resolved_ids: &[&'static str],
            forced_err: Option<&'static str>,
        ) -> Self {
            Self {
                name,
                resolved_ids: resolved_ids.iter().copied().collect(),
                forced_err,
                calls: Mutex::new(Vec::new()),
            }
        }

        fn call_snapshot(&self) -> Vec<(MediaMode, bool, Vec<String>)> {
            self.calls.lock().unwrap_or_else(|p| p.into_inner()).clone()
        }
    }

    impl ResolveBackend for SelectiveBackend {
        fn resolve_batch(
            &self,
            urls: &[String],
            mode: MediaMode,
            prefer_hls: bool,
            _cookie_file: Option<&Path>,
            on_resolved: &mut dyn FnMut(String, ResolvedStream),
        ) -> Result<(), String> {
            self.calls.lock().unwrap_or_else(|p| p.into_inner()).push((
                mode,
                prefer_hls,
                urls.to_vec(),
            ));
            if let Some(err) = self.forced_err {
                return Err(err.to_string());
            }
            for url in urls {
                if let Some(id) = extract_youtube_video_id(url) {
                    if self.resolved_ids.contains(id.as_str()) {
                        on_resolved(
                            id.clone(),
                            ResolvedStream {
                                stream_url: format!("https://{}/{id}", self.name),
                                audio_url: None,
                                user_agent: Some(self.name.to_string()),
                                duration_secs: Some(200.0),
                                expires_at: Instant::now() + Duration::from_secs(1800),
                                ready_at: None,
                                source: Some(self.name.to_string()),
                                itag: None,
                            },
                        );
                    }
                }
            }
            Ok(())
        }
    }

    #[test]
    fn chained_backend_uses_primary_and_falls_back_only_for_missed_urls() {
        let primary = Arc::new(SelectiveBackend::new("innertube", &["FIRST_OK_11"], None));
        let fallback = Arc::new(SelectiveBackend::new("yt-dlp", &["SECOND_FB22"], None));
        let chained = ChainedResolveBackend::new(
            Arc::clone(&primary) as Arc<dyn ResolveBackend>,
            Arc::clone(&fallback) as Arc<dyn ResolveBackend>,
        );

        let u1 = "https://music.youtube.com/watch?v=FIRST_OK_11".to_string();
        let u2 = "https://music.youtube.com/watch?v=SECOND_FB22".to_string();
        let mut got = Vec::new();
        chained
            .resolve_batch(
                &[u1, u2.clone()],
                MediaMode::Audio,
                false,
                None,
                &mut |id, stream| got.push((id, stream)),
            )
            .expect("chained resolve");

        assert_eq!(got.len(), 2);
        assert_eq!(got[0].0, "FIRST_OK_11");
        assert_eq!(got[0].1.source.as_deref(), Some("innertube"));
        assert_eq!(got[1].0, "SECOND_FB22");
        assert_eq!(got[1].1.source.as_deref(), Some("yt-dlp"));

        let fb_calls = fallback.call_snapshot();
        assert_eq!(fb_calls.len(), 1);
        assert_eq!(fb_calls[0].2, vec![u2]);
    }

    #[test]
    fn chained_backend_bypasses_primary_on_prefer_hls_retry() {
        let primary = Arc::new(SelectiveBackend::new("innertube", &["RETRY_HLS_1"], None));
        let fallback = Arc::new(SelectiveBackend::new("yt-dlp", &["RETRY_HLS_1"], None));
        let chained = ChainedResolveBackend::new(
            Arc::clone(&primary) as Arc<dyn ResolveBackend>,
            Arc::clone(&fallback) as Arc<dyn ResolveBackend>,
        );

        let u = "https://music.youtube.com/watch?v=RETRY_HLS_1".to_string();
        let mut got = Vec::new();
        chained
            .resolve_batch(&[u], MediaMode::Audio, true, None, &mut |id, s| {
                got.push((id, s))
            })
            .expect("retry hls");

        assert!(primary.call_snapshot().is_empty());
        let fb_calls = fallback.call_snapshot();
        assert_eq!(fb_calls.len(), 1);
        assert!(fb_calls[0].1);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].1.source.as_deref(), Some("yt-dlp"));
    }

    #[test]
    fn chained_backend_stops_without_fallback_on_rate_limit_or_bot_check() {
        let primary = Arc::new(SelectiveBackend::new(
            "innertube",
            &[],
            Some("rate limited by remote service (HTTP 429)"),
        ));
        let fallback = Arc::new(SelectiveBackend::new("yt-dlp", &["TRACK_429_1"], None));
        let chained = ChainedResolveBackend::new(
            Arc::clone(&primary) as Arc<dyn ResolveBackend>,
            Arc::clone(&fallback) as Arc<dyn ResolveBackend>,
        );

        let u = "https://music.youtube.com/watch?v=TRACK_429_1".to_string();
        let err = chained
            .resolve_batch(&[u], MediaMode::Audio, false, None, &mut |_, _| {})
            .expect_err("rate limit must abort chain");
        assert!(err.contains("429"));
        assert!(fallback.call_snapshot().is_empty());
    }

    #[test]
    fn audio_retry_format_prefers_direct_https_over_broken_hls() {
        let retry_fmt = YtDlpBackend::select_format_expr(MediaMode::Audio, true, true);
        let direct_pos = retry_fmt
            .find("bestaudio[ext=webm][protocol^=http][protocol!*=m3u8]")
            .expect("direct https webm clause");
        let hls_pos = retry_fmt
            .find("bestaudio[protocol*=m3u8]")
            .expect("hls fallback clause");
        assert!(direct_pos < hls_pos);
    }

    #[test]
    fn audio_format_expr_respects_high_quality_setting() {
        let hq = YtDlpBackend::select_format_expr(MediaMode::Audio, false, true);
        let std = YtDlpBackend::select_format_expr(MediaMode::Audio, false, false);
        assert!(hq.starts_with("bestaudio[abr>=200]"));
        assert!(std.starts_with("bestaudio[abr<=165]"));
    }

    #[test]
    fn set_high_quality_updates_backend_and_clears_cached_streams() {
        let backend = Arc::new(MockBackend::new(Duration::ZERO));
        let resolver = StreamResolver::with_backend(
            Arc::clone(&backend) as Arc<dyn ResolveBackend>,
            None,
            false,
            Duration::ZERO,
        );
        let url = "https://music.youtube.com/watch?v=HQ_CACHE_1".to_string();
        resolver.shared.insert_cache_entry(
            ("HQ_CACHE_1".to_string(), MediaMode::Audio),
            ResolvedStream {
                stream_url: "https://cdn.example/128.webm".to_string(),
                audio_url: None,
                user_agent: None,
                duration_secs: Some(200.0),
                expires_at: Instant::now() + Duration::from_secs(600),
                ready_at: None,
                source: Some("mock".to_string()),
                itag: None,
            },
            0,
        );
        assert!(resolver.get_cached(&url, MediaMode::Audio).is_some());
        resolver.set_high_quality(false);
        assert!(resolver.get_cached(&url, MediaMode::Audio).is_none());
    }

    #[test]
    fn detects_epbp_activation_delay_for_query_and_path_flags() {
        assert_eq!(
            stream_activation_delay(
                "https://rr1.googlevideo.com/videoplayback?itag=251&epbp=1&expire=1700003600",
                None
            ),
            Some(EPBP_ACTIVATION_DELAY)
        );
        assert_eq!(
            stream_activation_delay(
                "https://rr1.googlevideo.com/videoplayback?epbp=1#frag",
                None
            ),
            Some(EPBP_ACTIVATION_DELAY)
        );
        assert_eq!(
            stream_activation_delay(
                "https://manifest.googlevideo.com/api/manifest/hls_playlist/epbp/1/index.m3u8",
                None
            ),
            Some(EPBP_ACTIVATION_DELAY)
        );
        assert_eq!(
            stream_activation_delay(
                "https://manifest.googlevideo.com/api/manifest/hls_playlist/EPBP/1",
                None
            ),
            Some(EPBP_ACTIVATION_DELAY)
        );
        assert_eq!(
            stream_activation_delay(
                "https://rr1.googlevideo.com/videoplayback?itag=137",
                Some("https://rr1.googlevideo.com/videoplayback?itag=251&epbp=1")
            ),
            Some(EPBP_ACTIVATION_DELAY)
        );
        // Must ignore non-1 values and unrelated URLs.
        assert_eq!(
            stream_activation_delay(
                "https://rr1.googlevideo.com/videoplayback?itag=251&epbp=0",
                None
            ),
            None
        );
        assert_eq!(
            stream_activation_delay(
                "https://rr1.googlevideo.com/videoplayback?itag=251&epbp=10",
                None
            ),
            None
        );
        assert_eq!(
            stream_activation_delay(
                "https://rr1.googlevideo.com/videoplayback?itag=251&expire=1700003600",
                None
            ),
            None
        );
        // VISIONOS and IOS_PRODUCER unlock immediately at T=0s (no 6s sleep), while TVHTML5 waits.
        assert_eq!(
            stream_activation_delay(
                "https://rr1.googlevideo.com/videoplayback?itag=251&c=VISIONOS&epbp=1",
                None
            ),
            None
        );
        assert_eq!(
            stream_activation_delay(
                "https://rr1.googlevideo.com/videoplayback?itag=140&c=IOS_PRODUCER&epbp=1",
                None
            ),
            None
        );
        assert_eq!(
            stream_activation_delay(
                "https://rr1.googlevideo.com/videoplayback?itag=251&c=TVHTML5&epbp=1",
                None
            ),
            Some(EPBP_ACTIVATION_DELAY)
        );
    }

    #[test]
    fn parse_yt_dlp_print_line_sets_ready_at_only_when_epbp_present() {
        let normal = "M83nVWOlQ0k\t208\tNA\thttps://rr1.googlevideo.com/videoplayback?itag=251&expire=1700003600\n";
        let (_, normal_stream) =
            parse_yt_dlp_print_line(normal, 1_700_000_000).expect("normal line");
        assert!(normal_stream.ready_at.is_none());

        let delayed = "w4nihuYVTW0\t208\tNA\thttps://rr1.googlevideo.com/videoplayback?itag=251&epbp=1&expire=1700003600\n";
        let (_, delayed_stream) =
            parse_yt_dlp_print_line(delayed, 1_700_000_000).expect("epbp=1 line");
        assert!(delayed_stream.ready_at.is_some());
    }

    #[test]
    fn video_only_format_expr_avoids_av1_and_prefers_direct_https_over_hls() {
        let expr = select_video_only_format_expr(720);
        let direct_no_av1 = expr
            .find("bestvideo[height<=720][vcodec!=av01][protocol^=http][protocol!*=m3u8]")
            .expect("direct https non-av1 clause");
        let fallback_any = expr
            .find("bestvideo[height<=720]/best[height<=720]/best")
            .expect("fallback clause");
        assert!(direct_no_av1 < fallback_any);
    }

    #[test]
    fn extract_stream_itag_parses_query_and_hls_path() {
        assert_eq!(
            extract_stream_itag(
                "https://rr1.googlevideo.com/videoplayback?itag=251&expire=1700003600"
            ),
            Some(251)
        );
        assert_eq!(
            extract_stream_itag(
                "https://manifest.googlevideo.com/api/manifest/hls_playlist/itag/141/index.m3u8"
            ),
            Some(141)
        );
        assert_eq!(
            extract_stream_itag("https://example.com/no-itag.m3u8"),
            None
        );
    }
}
