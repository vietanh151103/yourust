//! Dedicated-thread `libmpv2` playback engine and event/command channel.

use crate::queue::{PlayQueue, QueueItem, RepeatMode};
use libmpv2::events::Event;
use libmpv2::{mpv_end_file_reason, Mpv};
use log::{debug, warn};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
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
}

impl Default for PlayerConfig {
    fn default() -> Self {
        Self {
            initial_volume: 80,
            yt_dlp_path: None,
            js_runtime: "node".to_string(),
            cookie_file: None,
            audio_device_null: false,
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
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (event_tx, event_rx) = mpsc::channel();
        let (init_tx, init_rx) = mpsc::sync_channel::<Result<(), PlayerError>>(1);

        let join_handle = thread::Builder::new()
            .name("yourust-player".to_string())
            .spawn(move || {
                run_player_thread(config, cmd_rx, event_tx, init_tx);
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
}

impl PlayerWorker {
    fn new(config: &PlayerConfig, event_tx: Sender<PlayerEvent>) -> Result<Self, PlayerError> {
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
            init.set_option("video", "no")?;
            init.set_option("idle", "yes")?;
            init.set_option("terminal", "no")?;
            init.set_option("ytdl-format", "bestaudio")?;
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

    fn load_current_track(&mut self) {
        let Some(item) = self.queue.current().cloned() else {
            self.stop_playback();
            return;
        };

        self.paused = false;
        self.track_started_emitted = false;
        self.force_pos_emit = true;

        if let Err(err) = self.mpv.set_property("pause", false) {
            warn!("failed to clear pause before loading track: {err}");
        }

        if let Err(err) = self
            .mpv
            .command("loadfile", &[item.url.as_str(), "replace"])
        {
            self.emit(PlayerEvent::Error(format!("mpv loadfile failed: {err}")));
            self.set_state(PlaybackState::Stopped);
            return;
        }

        debug!("loading track into mpv");
        self.set_state(PlaybackState::Buffering);
    }

    fn stop_playback(&mut self) {
        self.paused = false;
        self.track_started_emitted = false;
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
            PlayerCommand::Shutdown => return true,
        }
        false
    }

    fn handle_mpv_signal(&mut self, signal: MpvSignal) -> bool {
        match signal {
            MpvSignal::FileLoaded => {
                self.emit_track_started_if_needed();
            }
            MpvSignal::PlaybackRestart => {
                self.emit_track_started_if_needed();
                if self.paused {
                    self.set_state(PlaybackState::Paused);
                } else {
                    self.set_state(PlaybackState::Playing);
                    self.force_pos_emit = true;
                    self.maybe_emit_position();
                }
            }
            MpvSignal::EndFile(reason) => {
                let finished_item = self.queue.current().cloned();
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
            PlaybackState::Playing | PlaybackState::Buffering => 0.08,
            PlaybackState::Paused | PlaybackState::Stopped => 0.2,
        }
    }
}

enum MpvSignal {
    FileLoaded,
    PlaybackRestart,
    EndFile(libmpv2::EndFileReason),
    Shutdown,
    Other,
}

impl MpvSignal {
    fn from_event(ev: Event<'_>) -> Self {
        match ev {
            Event::FileLoaded => Self::FileLoaded,
            Event::PlaybackRestart => Self::PlaybackRestart,
            Event::EndFile(reason) => Self::EndFile(reason),
            Event::Shutdown => Self::Shutdown,
            _ => Self::Other,
        }
    }
}

fn run_player_thread(
    config: PlayerConfig,
    cmd_rx: Receiver<PlayerCommand>,
    event_tx: Sender<PlayerEvent>,
    init_tx: mpsc::SyncSender<Result<(), PlayerError>>,
) {
    let mut worker = match PlayerWorker::new(&config, event_tx) {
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
                    worker.emit(PlayerEvent::Error(format!("mpv event error: {err}")));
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
                        worker.emit(PlayerEvent::Error(format!("mpv event error: {err}")));
                    }
                    None => break,
                }
            }
        }

        worker.maybe_emit_position();
    }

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
