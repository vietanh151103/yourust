//! Dedicated-thread `libmpv2` playback engine and event/command channel.

use crate::queue::{PlayQueue, QueueItem, RepeatMode};
use crate::resolver::{
    needs_stream_resolution, MediaMode, ResolveBackend, ResolveOutcome, ResolvedStream,
    StreamResolver, DEFAULT_PREFETCH_INTERVAL,
};
use libmpv2::events::Event;
use libmpv2::{mpv_end_file_reason, Mpv};
use log::{debug, info, warn};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use thiserror::Error;

const POSITION_UPDATE_INTERVAL: Duration = Duration::from_millis(500);

/// High-level playback state exposed to the UI and platform integrations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlaybackState {
    #[default]
    Stopped,
    Buffering,
    Playing,
    Paused,
}

/// Reason a track finished playing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    Eof,
    Stopped,
    Error,
}

/// Configuration passed when spawning [`PlayerHandle`].
#[derive(Debug, Clone)]
pub struct PlayerConfig {
    /// Initial volume (`0..=100`).
    pub initial_volume: u8,
    /// Optional path to `yt-dlp.exe`.
    pub yt_dlp_path: Option<PathBuf>,
    /// JavaScript runtime passed to `yt-dlp` via `js-runtimes=...` (e.g. `"node"`).
    pub js_runtime: String,
    /// Optional Netscape cookie file path for `yt-dlp` (never logged).
    pub cookie_file: Option<PathBuf>,
    /// Use mpv null audio output (`ao=null`), intended for headless tests.
    pub audio_device_null: bool,
    /// Optional cache directory passed to `yt-dlp --cache-dir` for faster extractor reuse.
    pub cache_dir: Option<PathBuf>,
    /// Enables background stream prefetching for queue-next and featured tracks.
    pub enable_prefetch: bool,
}

impl Default for PlayerConfig {
    fn default() -> Self {
        Self {
            initial_volume: 80,
            yt_dlp_path: None,
            js_runtime: "node".to_string(),
            cookie_file: None,
            audio_device_null: false,
            cache_dir: None,
            enable_prefetch: true,
        }
    }
}

/// Commands accepted by the playback thread.
#[derive(Debug, Clone)]
pub enum PlayerCommand {
    /// Replaces the queue with a single track and starts playing it immediately.
    PlayTrack(QueueItem),
    /// Replaces the queue and starts at `start_index`.
    SetQueue {
        items: Vec<QueueItem>,
        start_index: usize,
    },
    /// Appends a track to the end of the queue.
    Enqueue(QueueItem),
    /// Inserts a track immediately after the current track to play next.
    InsertNext(QueueItem),
    /// Advances to the next track in the queue.
    Next,
    /// Moves to the previous track in the queue.
    Previous,
    /// Jumps to a specific queue index and starts playing it.
    JumpTo(usize),
    /// Pauses playback.
    Pause,
    /// Resumes playback.
    Resume,
    /// Toggles between paused and playing.
    TogglePause,
    /// Stops playback.
    Stop,
    /// Seeks to an absolute position in seconds.
    SeekAbsolute(f64),
    /// Seeks relative to the current position in seconds.
    SeekRelative(f64),
    /// Sets volume (`0..=100`).
    SetVolume(u8),
    /// Updates queue repeat mode.
    SetRepeat(RepeatMode),
    /// Updates or clears the Netscape cookie file path passed to yt-dlp.
    SetCookieFile(Option<PathBuf>),
    /// Prefetches upcoming or featured track URLs in the background without blocking playback.
    Prefetch(Vec<String>),
    /// Switches between Audio-only (`Bài hát`) and synchronized Video playback window.
    SetMediaMode(MediaMode),
    /// Switches media mode and optionally updates the paired Music Video URL on the current track.
    SetMediaModeWithVideo {
        mode: MediaMode,
        video_url: Option<String>,
    },
    /// Gracefully stops mpv and exits the player thread.
    Shutdown,
}

/// Events emitted by the playback thread to consumers.
#[derive(Debug, Clone, PartialEq)]
pub enum PlayerEvent {
    StateChanged(PlaybackState),
    TrackStarted {
        item: QueueItem,
        duration_secs: Option<f64>,
    },
    Position {
        position_secs: f64,
        duration_secs: Option<f64>,
    },
    VolumeChanged(u8),
    QueueChanged {
        len: usize,
        current_index: Option<usize>,
    },
    TrackEnded {
        item: Option<QueueItem>,
        reason: EndReason,
    },
    StreamResolved {
        via: String,
        elapsed_ms: u64,
        from_cache: bool,
    },
    MediaModeChanged(MediaMode),
    Error(String),
}

/// Errors returned while starting or controlling the player.
#[derive(Debug, Error)]
pub enum PlayerError {
    #[error("failed to initialize libmpv: {0}")]
    MpvInit(String),
    #[error("failed to spawn player thread: {0}")]
    ThreadSpawn(#[from] std::io::Error),
    #[error("player command channel is closed")]
    ChannelClosed,
    #[error("cookie path is not valid UTF-8")]
    InvalidCookiePath,
}

/// Formats `ytdl-raw-options` for mpv without logging sensitive paths.
pub fn build_ytdl_raw_options(
    js_runtime: &str,
    cookie_file: Option<&Path>,
) -> Result<String, PlayerError> {
    let mut parts = vec!["no-playlist=".to_string()];
    let rt = js_runtime.trim();
    if !rt.is_empty() {
        parts.push(format!("js-runtimes={rt}"));
    }
    if let Some(path) = cookie_file {
        let raw = path.to_str().ok_or(PlayerError::InvalidCookiePath)?;
        if raw.contains(',') || raw.contains('=') {
            parts.push(format!("cookies=[{raw}]"));
        } else {
            parts.push(format!("cookies={raw}"));
        }
    }
    Ok(parts.join(","))
}

/// Handle to control the background playback thread.
pub struct PlayerHandle {
    cmd_tx: Sender<PlayerCommand>,
    join_handle: Option<JoinHandle<()>>,
}

impl PlayerHandle {
    /// Spawns the dedicated `yourust-player` thread and initializes `libmpv2`.
    pub fn spawn(config: PlayerConfig) -> Result<(Self, Receiver<PlayerEvent>), PlayerError> {
        let resolver = StreamResolver::new(
            config.yt_dlp_path.clone(),
            config.js_runtime.clone(),
            config.cache_dir.clone(),
            config.cookie_file.clone(),
            config.enable_prefetch,
        );
        Self::spawn_with_resolver(config, resolver)
    }

    /// Spawns the playback thread with a caller-supplied [`ResolveBackend`].
    pub fn spawn_with_backend(
        config: PlayerConfig,
        backend: Arc<dyn ResolveBackend>,
    ) -> Result<(Self, Receiver<PlayerEvent>), PlayerError> {
        let resolver = StreamResolver::with_backend(
            backend,
            config.cookie_file.clone(),
            config.enable_prefetch,
            DEFAULT_PREFETCH_INTERVAL,
        );
        Self::spawn_with_resolver(config, resolver)
    }

    #[cfg(test)]
    pub(crate) fn spawn_with_backend_with_interval(
        config: PlayerConfig,
        backend: Arc<dyn ResolveBackend>,
        prefetch_min_interval: Duration,
    ) -> Result<(Self, Receiver<PlayerEvent>), PlayerError> {
        let resolver = StreamResolver::with_backend(
            backend,
            config.cookie_file.clone(),
            config.enable_prefetch,
            prefetch_min_interval,
        );
        Self::spawn_with_resolver(config, resolver)
    }

    fn spawn_with_resolver(
        config: PlayerConfig,
        resolver: StreamResolver,
    ) -> Result<(Self, Receiver<PlayerEvent>), PlayerError> {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (event_tx, event_rx) = mpsc::channel();
        let (init_tx, init_rx) = mpsc::sync_channel::<Result<(), PlayerError>>(1);

        let join_handle = thread::Builder::new()
            .name("yourust-player".to_string())
            .spawn(move || {
                run_player_thread(config, resolver, cmd_rx, event_tx, init_tx);
            })?;

        match init_rx.recv() {
            Ok(Ok(())) => Ok((
                Self {
                    cmd_tx,
                    join_handle: Some(join_handle),
                },
                event_rx,
            )),
            Ok(Err(err)) => {
                let _ = join_handle.join();
                Err(err)
            }
            Err(_) => {
                let _ = join_handle.join();
                Err(PlayerError::MpvInit(
                    "player thread exited before completing initialization".to_string(),
                ))
            }
        }
    }

    /// Sends a raw [`PlayerCommand`] to the player thread.
    pub fn send(&self, cmd: PlayerCommand) -> Result<(), PlayerError> {
        self.cmd_tx
            .send(cmd)
            .map_err(|_| PlayerError::ChannelClosed)
    }

    pub fn play_track(&self, item: QueueItem) -> Result<(), PlayerError> {
        self.send(PlayerCommand::PlayTrack(item))
    }

    pub fn set_queue(&self, items: Vec<QueueItem>, start_index: usize) -> Result<(), PlayerError> {
        self.send(PlayerCommand::SetQueue { items, start_index })
    }

    pub fn enqueue(&self, item: QueueItem) -> Result<(), PlayerError> {
        self.send(PlayerCommand::Enqueue(item))
    }

    pub fn insert_next(&self, item: QueueItem) -> Result<(), PlayerError> {
        self.send(PlayerCommand::InsertNext(item))
    }

    pub fn next(&self) -> Result<(), PlayerError> {
        self.send(PlayerCommand::Next)
    }

    pub fn previous(&self) -> Result<(), PlayerError> {
        self.send(PlayerCommand::Previous)
    }

    pub fn jump_to(&self, index: usize) -> Result<(), PlayerError> {
        self.send(PlayerCommand::JumpTo(index))
    }

    pub fn pause(&self) -> Result<(), PlayerError> {
        self.send(PlayerCommand::Pause)
    }

    pub fn resume(&self) -> Result<(), PlayerError> {
        self.send(PlayerCommand::Resume)
    }

    pub fn toggle_pause(&self) -> Result<(), PlayerError> {
        self.send(PlayerCommand::TogglePause)
    }

    pub fn stop(&self) -> Result<(), PlayerError> {
        self.send(PlayerCommand::Stop)
    }

    pub fn seek_absolute(&self, secs: f64) -> Result<(), PlayerError> {
        self.send(PlayerCommand::SeekAbsolute(secs))
    }

    pub fn seek_relative(&self, delta_secs: f64) -> Result<(), PlayerError> {
        self.send(PlayerCommand::SeekRelative(delta_secs))
    }

    pub fn set_volume(&self, volume: u8) -> Result<(), PlayerError> {
        self.send(PlayerCommand::SetVolume(volume))
    }

    pub fn set_repeat(&self, mode: RepeatMode) -> Result<(), PlayerError> {
        self.send(PlayerCommand::SetRepeat(mode))
    }

    pub fn set_cookie_file(&self, path: Option<PathBuf>) -> Result<(), PlayerError> {
        self.send(PlayerCommand::SetCookieFile(path))
    }

    pub fn prefetch_urls(&self, urls: Vec<String>) -> Result<(), PlayerError> {
        self.send(PlayerCommand::Prefetch(urls))
    }

    pub fn set_media_mode(&self, mode: MediaMode) -> Result<(), PlayerError> {
        self.send(PlayerCommand::SetMediaMode(mode))
    }

    pub fn set_media_mode_with_video(
        &self,
        mode: MediaMode,
        video_url: Option<String>,
    ) -> Result<(), PlayerError> {
        self.send(PlayerCommand::SetMediaModeWithVideo { mode, video_url })
    }

    /// Signals the player thread to stop `mpv` and waits for it to exit cleanly.
    pub fn shutdown(&mut self) {
        let _ = self.cmd_tx.send(PlayerCommand::Shutdown);
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for PlayerHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct PlayerWorker {
    mpv: Mpv,
    js_runtime: String,
    queue: PlayQueue,
    state: PlaybackState,
    paused: bool,
    volume: u8,
    track_started_emitted: bool,
    last_pos_emit: Instant,
    force_pos_emit: bool,
    event_tx: Sender<PlayerEvent>,
    resolver: StreamResolver,
    resolve_tx: Sender<ResolveOutcome>,
    resolve_rx: Receiver<ResolveOutcome>,
    load_generation: u64,
    load_started_at: Option<Instant>,
    current_loaded_via_cache: bool,
    current_retried_direct: bool,
    media_mode: MediaMode,
    pending_start_secs: Option<f64>,
    preserve_pause_on_load: bool,
}

impl PlayerWorker {
    fn new(
        config: &PlayerConfig,
        resolver: StreamResolver,
        event_tx: Sender<PlayerEvent>,
    ) -> Result<Self, PlayerError> {
        let raw_opts = build_ytdl_raw_options(&config.js_runtime, config.cookie_file.as_deref())?;
        let initial_volume = config.initial_volume.min(100);
        let script_opts = config
            .yt_dlp_path
            .as_deref()
            .and_then(|p| p.to_str())
            .map(|s| format!("ytdl_hook-ytdl_path={s}"));

        let mpv = Mpv::with_initializer(|init| {
            init.set_option("load-scripts", "yes")?;
            init.set_option("ytdl", "yes")?;
            init.set_option("vid", "no")?;
            init.set_option("force-window", "no")?;
            init.set_option("hwdec", "auto-safe")?;
            init.set_option("osc", "no")?;
            init.set_option("keepaspect", "yes")?;
            init.set_option("title", "YouRust Video")?;
            init.set_option("geometry", "960x540")?;
            init.set_option(
                "vo",
                if config.audio_device_null {
                    "null"
                } else {
                    "gpu"
                },
            )?;
            init.set_option("idle", "yes")?;
            init.set_option("terminal", "no")?;
            init.set_option("ytdl-format", "bestaudio")?;
            init.set_option("cache", "yes")?;
            init.set_option("cache-secs", "10")?;
            init.set_option("cache-pause-initial", "no")?;
            init.set_option("demuxer-max-bytes", "16MiB")?;
            init.set_option("demuxer-max-back-bytes", "4MiB")?;
            init.set_option("demuxer-lavf-probesize", "65536")?;
            init.set_option("demuxer-lavf-analyzeduration", "0.5")?;
            init.set_option("network-timeout", "15")?;
            init.set_option(
                "demuxer-lavf-o",
                "reconnect=1,reconnect_streamed=1,reconnect_delay_max=5",
            )?;
            init.set_option("volume", i64::from(initial_volume))?;
            if config.audio_device_null {
                init.set_option("ao", "null")?;
            }
            if let Some(ref opts) = script_opts {
                init.set_option("script-opts", opts.as_str())?;
            }
            init.set_option("ytdl-raw-options", raw_opts.as_str())?;
            Ok(())
        })
        .map_err(|e| PlayerError::MpvInit(e.to_string()))?;

        // Intercept clicking [X] on the separate mpv video window so it returns cleanly to Audio mode.
        let _ = mpv.command(
            "keybind",
            &["CLOSE_WIN", "script-message yourust-close-video"],
        );

        let (resolve_tx, resolve_rx) = mpsc::channel();

        Ok(Self {
            mpv,
            js_runtime: config.js_runtime.clone(),
            queue: PlayQueue::new(),
            state: PlaybackState::Stopped,
            paused: false,
            volume: initial_volume,
            track_started_emitted: false,
            last_pos_emit: Instant::now(),
            force_pos_emit: false,
            event_tx,
            resolver,
            resolve_tx,
            resolve_rx,
            load_generation: 0,
            load_started_at: None,
            current_loaded_via_cache: false,
            current_retried_direct: false,
            media_mode: MediaMode::Audio,
            pending_start_secs: None,
            preserve_pause_on_load: false,
        })
    }

    fn emit(&self, ev: PlayerEvent) {
        let _ = self.event_tx.send(ev);
    }

    fn set_state(&mut self, next: PlaybackState) {
        if self.state != next {
            self.state = next;
            self.emit(PlayerEvent::StateChanged(next));
        }
    }

    fn emit_queue_changed(&self) {
        self.emit(PlayerEvent::QueueChanged {
            len: self.queue.len(),
            current_index: self.queue.current_index(),
        });
    }

    fn apply_resume_and_video_options(&self, mode: MediaMode, external_audio: Option<&str>) {
        if let Err(err) = self.mpv.set_property("pause", self.preserve_pause_on_load) {
            warn!("failed to apply pause state on load: {err}");
        }
        match self.pending_start_secs {
            Some(pos) => {
                let start_str = format!("{pos:.3}");
                if let Err(err) = self.mpv.set_property("start", start_str.as_str()) {
                    warn!("failed to set start={start_str}: {err}");
                }
            }
            None => {
                let _ = self.mpv.set_property("start", "none");
            }
        }
        let vid_val = match mode {
            MediaMode::Audio => "no",
            MediaMode::Video => "auto",
        };
        if let Err(err) = self.mpv.set_property("vid", vid_val) {
            warn!("failed to set vid={vid_val}: {err}");
        }
        if mode == MediaMode::Video {
            if let Some(audio_url) = external_audio {
                if let Err(err) = self
                    .mpv
                    .command("change-list", &["audio-files", "set", audio_url])
                {
                    warn!("failed to attach external audio stream: {err}");
                }
                return;
            }
        }
        let _ = self.mpv.command("change-list", &["audio-files", "clr", ""]);
    }

    fn load_resolved_stream(&mut self, resolved: &ResolvedStream, mode: MediaMode) -> bool {
        self.apply_resume_and_video_options(mode, resolved.audio_url.as_deref());
        if let Err(err) = self.mpv.set_property("ytdl", "no") {
            warn!("failed to disable ytdl for direct stream: {err}");
        }
        if let Some(ref ua) = resolved.user_agent {
            if let Err(err) = self.mpv.set_property("user-agent", ua.as_str()) {
                warn!("failed to set mpv user-agent: {err}");
            }
        }
        if let Err(err) = self
            .mpv
            .command("loadfile", &[resolved.stream_url.as_str(), "replace"])
        {
            self.emit(PlayerEvent::Error(format!("mpv loadfile failed: {err}")));
            self.set_state(PlaybackState::Stopped);
            return false;
        }
        true
    }

    fn schedule_queue_prefetch(&self) {
        let Some(cur_idx) = self.queue.current_index() else {
            return;
        };
        let repeat = self.queue.repeat_mode();
        if repeat == RepeatMode::One {
            return;
        }
        let items = self.queue.items();
        if items.len() <= 1 {
            return;
        }

        let mut urls = Vec::with_capacity(2);
        for offset in 1..=2usize {
            let next_idx = if cur_idx + offset < items.len() {
                Some(cur_idx + offset)
            } else if repeat == RepeatMode::All {
                let wrapped = (cur_idx + offset) % items.len();
                (wrapped != cur_idx).then_some(wrapped)
            } else {
                None
            };
            if let Some(idx) = next_idx {
                if let Some(item) = items.get(idx) {
                    let target_url = item.active_url(self.media_mode).to_string();
                    if needs_stream_resolution(&target_url) && !urls.contains(&target_url) {
                        urls.push(target_url);
                    }
                }
            }
        }

        if !urls.is_empty() {
            self.resolver.prefetch_urls(urls, self.media_mode, true);
        }
    }

    fn load_current_track(&mut self) {
        self.load_current_track_with_resume(None, false);
    }

    fn load_current_track_with_resume(&mut self, resume_pos: Option<f64>, preserve_paused: bool) {
        let Some(item) = self.queue.current().cloned() else {
            self.stop_playback();
            return;
        };

        self.load_generation = self.load_generation.saturating_add(1);
        self.load_started_at = Some(Instant::now());
        self.current_loaded_via_cache = false;
        self.current_retried_direct = false;
        self.paused = preserve_paused;
        self.preserve_pause_on_load = preserve_paused;
        self.pending_start_secs = resume_pos.filter(|p| p.is_finite() && *p > 0.0);
        self.track_started_emitted = false;
        self.force_pos_emit = true;

        let mode = self.media_mode;
        let active_url = item.active_url(mode).to_string();
        if !needs_stream_resolution(&active_url) {
            self.apply_resume_and_video_options(mode, None);
            let ytdl_fmt = match mode {
                MediaMode::Audio => "bestaudio",
                MediaMode::Video => "bestvideo[height<=1080]+bestaudio/best",
            };
            let _ = self.mpv.set_property("ytdl-format", ytdl_fmt);
            let _ = self.mpv.set_property("ytdl", "yes");
            if let Err(err) = self
                .mpv
                .command("loadfile", &[active_url.as_str(), "replace"])
            {
                self.emit(PlayerEvent::Error(format!("mpv loadfile failed: {err}")));
                self.set_state(PlaybackState::Stopped);
                return;
            }
            debug!("loading direct/local track into mpv ({mode:?})");
            self.set_state(PlaybackState::Buffering);
            self.schedule_queue_prefetch();
            return;
        }

        if let Some(resolved) = self.resolver.get_cached(&active_url, mode) {
            let via = resolved
                .source
                .clone()
                .unwrap_or_else(|| "cache".to_string());
            info!("stream cache hit ({via}, {mode:?}); loading direct URL");
            self.emit(PlayerEvent::StreamResolved {
                via,
                elapsed_ms: 0,
                from_cache: true,
            });
            if self.load_resolved_stream(&resolved, mode) {
                self.current_loaded_via_cache = true;
                self.set_state(PlaybackState::Buffering);
                self.schedule_queue_prefetch();
            }
            return;
        }

        // Stop previous track immediately while resolving URL asynchronously so clicks feel responsive.
        let _ = self.mpv.command("stop", &[]);
        self.set_state(PlaybackState::Buffering);
        self.resolver.resolve_async(
            self.load_generation,
            active_url,
            mode,
            false,
            self.resolve_tx.clone(),
        );
    }

    fn set_media_mode(&mut self, next_mode: MediaMode) {
        self.set_media_mode_with_video(next_mode, None);
    }

    fn set_media_mode_with_video(&mut self, next_mode: MediaMode, video_url: Option<String>) {
        let mut active_video_changed = false;
        if let Some(vurl) = video_url {
            if let Some(cur) = self.queue.current_mut() {
                if cur.video_url.as_deref() != Some(vurl.as_str()) {
                    cur.video_url = Some(vurl);
                    if next_mode == MediaMode::Video {
                        active_video_changed = true;
                    }
                }
            }
        }

        if self.media_mode == next_mode && !active_video_changed {
            return;
        }
        let resume_pos = if self.state != PlaybackState::Stopped {
            self.mpv
                .get_property::<f64>("time-pos")
                .ok()
                .filter(|p| p.is_finite() && *p > 0.25)
        } else {
            None
        };
        let was_paused = self.paused;
        let mode_changed = self.media_mode != next_mode;
        self.media_mode = next_mode;
        if mode_changed {
            self.emit(PlayerEvent::MediaModeChanged(next_mode));
        }

        if next_mode == MediaMode::Audio {
            let _ = self.mpv.set_property("vid", "no");
            let _ = self.mpv.command("change-list", &["audio-files", "clr", ""]);
        }

        if self.state != PlaybackState::Stopped && self.queue.current().is_some() {
            self.load_current_track_with_resume(resume_pos, was_paused);
        }
    }

    fn handle_resolve_outcome(&mut self, outcome: ResolveOutcome) {
        if outcome.generation != self.load_generation {
            debug!(
                "ignoring stale resolve outcome (gen={} current={})",
                outcome.generation, self.load_generation
            );
            return;
        }
        match outcome.result {
            Ok(resolved) => {
                let via = resolved
                    .source
                    .clone()
                    .unwrap_or_else(|| "unknown".to_string());
                info!(
                    "resolved stream URL via {via} ({:?}) in {} ms",
                    outcome.mode, outcome.elapsed_ms
                );
                self.emit(PlayerEvent::StreamResolved {
                    via,
                    elapsed_ms: outcome.elapsed_ms,
                    from_cache: false,
                });
                if self.load_resolved_stream(&resolved, outcome.mode) {
                    self.current_loaded_via_cache = true;
                    self.set_state(PlaybackState::Buffering);
                    self.schedule_queue_prefetch();
                }
            }
            Err(err) => {
                warn!("async stream resolve failed ({err}); falling back to mpv ytdl_hook");
                self.apply_resume_and_video_options(outcome.mode, None);
                let ytdl_fmt = match outcome.mode {
                    MediaMode::Audio => "bestaudio",
                    MediaMode::Video => "bestvideo[height<=1080]+bestaudio/best",
                };
                let _ = self.mpv.set_property("ytdl-format", ytdl_fmt);
                let _ = self.mpv.set_property("ytdl", "yes");
                if let Err(mpv_err) = self
                    .mpv
                    .command("loadfile", &[outcome.original_url.as_str(), "replace"])
                {
                    self.emit(PlayerEvent::Error(format!(
                        "mpv loadfile failed: {mpv_err}"
                    )));
                    self.set_state(PlaybackState::Stopped);
                } else {
                    self.set_state(PlaybackState::Buffering);
                }
            }
        }
    }

    fn retry_direct_load_with_hls(&mut self, item: QueueItem) -> bool {
        if !(self.current_loaded_via_cache
            && !self.track_started_emitted
            && !self.current_retried_direct)
        {
            return false;
        }
        let active_url = item.active_url(self.media_mode).to_string();
        warn!("direct stream failed before playback started; re-resolving once with HLS");
        self.resolver.invalidate(&active_url, self.media_mode);
        self.current_retried_direct = true;
        self.current_loaded_via_cache = false;
        self.load_generation = self.load_generation.saturating_add(1);
        self.set_state(PlaybackState::Buffering);
        self.resolver.resolve_async(
            self.load_generation,
            active_url,
            self.media_mode,
            true,
            self.resolve_tx.clone(),
        );
        true
    }

    fn handle_mpv_wait_error(&mut self, err_msg: String) {
        if let Some(item) = self.queue.current().cloned() {
            if self.retry_direct_load_with_hls(item) {
                return;
            }
        }
        self.emit(PlayerEvent::Error(format!("mpv event error: {err_msg}")));
        if !self.track_started_emitted && self.state != PlaybackState::Stopped {
            let finished_item = self.queue.current().cloned();
            self.emit(PlayerEvent::TrackEnded {
                item: finished_item,
                reason: EndReason::Error,
            });
            self.set_state(PlaybackState::Stopped);
        }
    }

    fn stop_playback(&mut self) {
        self.load_generation = self.load_generation.saturating_add(1);
        self.load_started_at = None;
        self.current_loaded_via_cache = false;
        self.current_retried_direct = false;
        self.pending_start_secs = None;
        self.preserve_pause_on_load = false;
        self.paused = false;
        self.track_started_emitted = false;
        let _ = self.mpv.set_property("vid", "no");
        let _ = self.mpv.set_property("start", "none");
        let _ = self.mpv.command("change-list", &["audio-files", "clr", ""]);
        if let Err(err) = self.mpv.command("stop", &[]) {
            warn!("mpv stop command failed: {err}");
        }
        self.set_state(PlaybackState::Stopped);
    }

    fn set_paused(&mut self, paused: bool) {
        if self.state == PlaybackState::Stopped {
            return;
        }
        if let Err(err) = self.mpv.set_property("pause", paused) {
            self.emit(PlayerEvent::Error(format!(
                "failed to set pause={paused}: {err}"
            )));
            return;
        }
        self.paused = paused;
        if paused {
            self.set_state(PlaybackState::Paused);
        } else if self.track_started_emitted {
            self.set_state(PlaybackState::Playing);
            self.force_pos_emit = true;
        }
    }

    fn emit_track_started_if_needed(&mut self) {
        if self.track_started_emitted {
            return;
        }
        let Some(mut item) = self.queue.current().cloned() else {
            return;
        };
        if item.title.is_none() {
            if let Ok(media_title) = self.mpv.get_property::<String>("media-title") {
                if !media_title.trim().is_empty() {
                    item.title = Some(media_title);
                }
            }
        }
        let duration_secs = self.mpv.get_property::<f64>("duration").ok();
        self.track_started_emitted = true;
        self.emit(PlayerEvent::TrackStarted {
            item,
            duration_secs,
        });
    }

    fn maybe_emit_position(&mut self) {
        if self.state != PlaybackState::Playing {
            return;
        }
        if !self.force_pos_emit && self.last_pos_emit.elapsed() < POSITION_UPDATE_INTERVAL {
            return;
        }
        if let Ok(pos) = self.mpv.get_property::<f64>("time-pos") {
            let duration_secs = self.mpv.get_property::<f64>("duration").ok();
            self.last_pos_emit = Instant::now();
            self.force_pos_emit = false;
            self.emit(PlayerEvent::Position {
                position_secs: pos.max(0.0),
                duration_secs,
            });
        }
    }

    /// Returns `true` when the worker should shut down.
    fn handle_command(&mut self, cmd: PlayerCommand) -> bool {
        match cmd {
            PlayerCommand::PlayTrack(item) => {
                self.queue.set_queue(vec![item], 0);
                self.emit_queue_changed();
                self.load_current_track();
            }
            PlayerCommand::SetQueue { items, start_index } => {
                self.queue.set_queue(items, start_index);
                self.emit_queue_changed();
                self.load_current_track();
            }
            PlayerCommand::Enqueue(item) => {
                self.queue.push(item);
                self.emit_queue_changed();
                self.schedule_queue_prefetch();
            }
            PlayerCommand::InsertNext(item) => {
                self.queue.insert_next(item);
                self.emit_queue_changed();
                self.schedule_queue_prefetch();
            }
            PlayerCommand::Next => {
                if self.queue.next_track().is_some() {
                    self.emit_queue_changed();
                    self.load_current_track();
                } else {
                    self.stop_playback();
                }
            }
            PlayerCommand::Previous => {
                if self.queue.previous().is_some() {
                    self.emit_queue_changed();
                    self.load_current_track();
                }
            }
            PlayerCommand::JumpTo(index) => {
                if self.queue.jump_to(index).is_some() {
                    self.emit_queue_changed();
                    self.load_current_track();
                }
            }
            PlayerCommand::Pause => self.set_paused(true),
            PlayerCommand::Resume => self.set_paused(false),
            PlayerCommand::TogglePause => self.set_paused(!self.paused),
            PlayerCommand::Stop => self.stop_playback(),
            PlayerCommand::SeekAbsolute(secs) => {
                let target = secs.max(0.0);
                if let Err(err) = self
                    .mpv
                    .command("seek", &[&format!("{target:.3}"), "absolute"])
                {
                    self.emit(PlayerEvent::Error(format!("seek failed: {err}")));
                } else {
                    self.force_pos_emit = true;
                }
            }
            PlayerCommand::SeekRelative(delta) => {
                if let Err(err) = self
                    .mpv
                    .command("seek", &[&format!("{delta:.3}"), "relative"])
                {
                    self.emit(PlayerEvent::Error(format!("relative seek failed: {err}")));
                } else {
                    self.force_pos_emit = true;
                }
            }
            PlayerCommand::SetVolume(vol) => {
                let clamped = vol.min(100);
                if let Err(err) = self.mpv.set_property("volume", i64::from(clamped)) {
                    self.emit(PlayerEvent::Error(format!("set volume failed: {err}")));
                } else {
                    self.volume = clamped;
                    self.emit(PlayerEvent::VolumeChanged(clamped));
                }
            }
            PlayerCommand::SetRepeat(mode) => {
                self.queue.set_repeat_mode(mode);
            }
            PlayerCommand::SetCookieFile(path) => {
                self.resolver.set_cookie_file(path.clone());
                match build_ytdl_raw_options(&self.js_runtime, path.as_deref()) {
                    Ok(raw_opts) => {
                        if let Err(err) =
                            self.mpv.set_property("ytdl-raw-options", raw_opts.as_str())
                        {
                            self.emit(PlayerEvent::Error(format!(
                                "failed to update ytdl-raw-options: {err}"
                            )));
                        }
                    }
                    Err(err) => {
                        self.emit(PlayerEvent::Error(err.to_string()));
                    }
                }
            }
            PlayerCommand::Prefetch(urls) => {
                self.resolver.prefetch_urls(urls, self.media_mode, false);
            }
            PlayerCommand::SetMediaMode(mode) => {
                self.set_media_mode(mode);
            }
            PlayerCommand::SetMediaModeWithVideo { mode, video_url } => {
                self.set_media_mode_with_video(mode, video_url);
            }
            PlayerCommand::Shutdown => return true,
        }
        false
    }

    fn handle_mpv_signal(&mut self, signal: MpvSignal) -> bool {
        match signal {
            MpvSignal::FileLoaded => {
                self.pending_start_secs = None;
                self.preserve_pause_on_load = false;
                let _ = self.mpv.set_property("start", "none");
                self.emit_track_started_if_needed();
                self.schedule_queue_prefetch();
            }
            MpvSignal::VideoWindowClosed => {
                info!("separate mpv video window closed by user; switching back to Audio mode");
                self.set_media_mode(MediaMode::Audio);
            }
            MpvSignal::PlaybackRestart => {
                self.emit_track_started_if_needed();
                if self.paused {
                    self.set_state(PlaybackState::Paused);
                } else {
                    if let Some(started_at) = self.load_started_at.take() {
                        info!(
                            "playback audio started in {} ms (direct_stream={})",
                            started_at.elapsed().as_millis(),
                            self.current_loaded_via_cache
                        );
                    }
                    self.set_state(PlaybackState::Playing);
                    self.force_pos_emit = true;
                    self.maybe_emit_position();
                    self.schedule_queue_prefetch();
                }
            }
            MpvSignal::EndFile(reason) => {
                let finished_item = self.queue.current().cloned();
                if reason == mpv_end_file_reason::Error {
                    if let Some(item) = finished_item.clone() {
                        if self.retry_direct_load_with_hls(item) {
                            return false;
                        }
                    }
                }

                if reason == mpv_end_file_reason::Eof {
                    self.emit(PlayerEvent::TrackEnded {
                        item: finished_item,
                        reason: EndReason::Eof,
                    });
                    if self.queue.advance_on_eof().is_some() {
                        self.emit_queue_changed();
                        self.load_current_track();
                    } else {
                        self.set_state(PlaybackState::Stopped);
                    }
                } else if reason == mpv_end_file_reason::Error {
                    self.emit(PlayerEvent::TrackEnded {
                        item: finished_item,
                        reason: EndReason::Error,
                    });
                    self.emit(PlayerEvent::Error(
                        "mpv ended playback with an error".to_string(),
                    ));
                    self.set_state(PlaybackState::Stopped);
                } else if reason == mpv_end_file_reason::Stop {
                    self.emit(PlayerEvent::TrackEnded {
                        item: finished_item,
                        reason: EndReason::Stopped,
                    });
                }
            }
            MpvSignal::Shutdown => return true,
            MpvSignal::Other => {}
        }
        false
    }

    fn wait_timeout_secs(&self) -> f64 {
        match self.state {
            PlaybackState::Buffering => 0.03,
            PlaybackState::Playing => 0.08,
            PlaybackState::Paused | PlaybackState::Stopped => 0.2,
        }
    }
}

enum MpvSignal {
    FileLoaded,
    PlaybackRestart,
    EndFile(libmpv2::EndFileReason),
    VideoWindowClosed,
    Shutdown,
    Other,
}

impl MpvSignal {
    fn from_event(ev: Event<'_>) -> Self {
        match ev {
            Event::FileLoaded => Self::FileLoaded,
            Event::PlaybackRestart => Self::PlaybackRestart,
            Event::EndFile(reason) => Self::EndFile(reason),
            Event::ClientMessage(args) if args.first().copied() == Some("yourust-close-video") => {
                Self::VideoWindowClosed
            }
            Event::Shutdown => Self::Shutdown,
            _ => Self::Other,
        }
    }
}

fn run_player_thread(
    config: PlayerConfig,
    resolver: StreamResolver,
    cmd_rx: Receiver<PlayerCommand>,
    event_tx: Sender<PlayerEvent>,
    init_tx: mpsc::SyncSender<Result<(), PlayerError>>,
) {
    let mut worker = match PlayerWorker::new(&config, resolver, event_tx) {
        Ok(w) => {
            let _ = init_tx.send(Ok(()));
            w
        }
        Err(err) => {
            let _ = init_tx.send(Err(err));
            return;
        }
    };

    'outer: loop {
        loop {
            match cmd_rx.try_recv() {
                Ok(cmd) => {
                    if worker.handle_command(cmd) {
                        break 'outer;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break 'outer,
            }
        }

        while let Ok(outcome) = worker.resolve_rx.try_recv() {
            worker.handle_resolve_outcome(outcome);
        }

        let timeout = worker.wait_timeout_secs();
        let first = worker
            .mpv
            .wait_event(timeout)
            .map(|r| r.map(MpvSignal::from_event));
        if let Some(ev_res) = first {
            match ev_res {
                Ok(sig) => {
                    if worker.handle_mpv_signal(sig) {
                        break 'outer;
                    }
                }
                Err(err) => {
                    worker.handle_mpv_wait_error(err.to_string());
                }
            }

            // Drain any remaining queued mpv events without blocking.
            loop {
                let next = worker
                    .mpv
                    .wait_event(0.0)
                    .map(|r| r.map(MpvSignal::from_event));
                match next {
                    Some(Ok(sig)) => {
                        if worker.handle_mpv_signal(sig) {
                            break 'outer;
                        }
                    }
                    Some(Err(err)) => {
                        worker.handle_mpv_wait_error(err.to_string());
                    }
                    None => break,
                }
            }
        }

        worker.maybe_emit_position();
    }

    worker.resolver.shutdown();
    let _ = worker.mpv.command("quit", &[]);
    debug!("yourust-player thread exited cleanly");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_ytdl_raw_options_with_and_without_cookies() {
        let no_cookie = build_ytdl_raw_options("node", None).expect("valid options");
        assert_eq!(no_cookie, "no-playlist=,js-runtimes=node");

        let standard = build_ytdl_raw_options("node", Some(Path::new(r"C:\app\cookies.txt")))
            .expect("valid options");
        assert_eq!(
            standard,
            r"no-playlist=,js-runtimes=node,cookies=C:\app\cookies.txt"
        );

        let comma = build_ytdl_raw_options("node", Some(Path::new(r"C:\a,b\cookies.txt")))
            .expect("valid options");
        assert_eq!(
            comma,
            r"no-playlist=,js-runtimes=node,cookies=[C:\a,b\cookies.txt]"
        );
    }
}
