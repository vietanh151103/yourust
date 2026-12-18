//! Native Windows Media Foundation AAC + WASAPI audio engine with lazy `libmpv2` fallback.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crossbeam_channel::{Sender, unbounded};
use log::warn;
use yourust_player::{
    ChainedResolveBackend, EndReason, MediaMode, PlaybackState, PlayerConfig, PlayerEvent,
    PlayerHandle, QueueItem, ResolveBackend, ResolvedStream, YtDlpBackend, extract_stream_itag,
    extract_youtube_video_id, parse_stream_ttl, stream_activation_delay,
};
use yourust_source::{
    AuthCookies, InnerTubeStreamClient, SourceError, StreamMediaKind, WinHttpTransport,
};

use crate::destination::Destination;
use crate::stream::DownloadFailure;

pub mod eq;
pub mod limiter;
#[cfg(windows)]
mod mf_audio;
#[cfg(windows)]
mod native;
pub mod reverb;
pub mod spectrum;
pub mod stereo;
pub mod tempo;
#[cfg(windows)]
mod wasapi;

pub enum AudioCmd {
    PlayTrack {
        generation: u64,
        video_id: String,
        title: String,
        at: Duration,
    },
    Prefetch(Vec<String>),
    SetCookieFile(Option<PathBuf>),
    SetHighQuality(bool),
    ClearNext,
    Pause,
    Resume,
    Stop,
    Handoff,
    Seek(Duration),
    Warm,
    SeekLive {
        pos: Duration,
        at: Instant,
    },
    Volume(f32),
    SetDestination(Destination),
    ListDevices(Sender<Vec<OutputDevice>>),
    SleepAt(Option<Instant>),
    SyncDsp,
}

#[derive(Clone, Debug)]
struct DspState {
    eq_on: bool,
    eq_gains: eq::Gains,
    eq_no_clip: bool,
    stereo: stereo::Settings,
    reverb_amount: u8,
    reverb_room: reverb::RoomSize,
    normalize: Normalize,
    speed: f32,
    keep_pitch: bool,
}

impl Default for DspState {
    fn default() -> Self {
        Self {
            eq_on: false,
            eq_gains: [0.0; 10],
            eq_no_clip: true,
            stereo: stereo::Settings::default(),
            reverb_amount: 0,
            reverb_room: reverb::RoomSize::default(),
            normalize: Normalize::Off,
            speed: 1.0,
            keep_pitch: true,
        }
    }
}

/// Builds an mpv `af` string (`lavfi=[...]`) representing EQ, stereo, reverb, and loudness settings.
pub fn build_mpv_af(
    eq_on: bool,
    gains: &eq::Gains,
    no_clip: bool,
    stereo: stereo::Settings,
    reverb_amount: u8,
    reverb_room: reverb::RoomSize,
    normalize: Normalize,
) -> String {
    let mut filters: Vec<String> = Vec::new();
    if eq_on {
        let max_gain = gains.iter().copied().fold(0.0f32, f32::max);
        if no_clip && max_gain > 0.05 {
            filters.push(format!("volume=-{max_gain:.2}dB"));
        }
        for (freq, gain) in eq::BANDS.iter().zip(gains.iter()) {
            let clamped = gain.clamp(-eq::MAX_DB, eq::MAX_DB);
            if clamped.abs() >= 0.05 {
                filters.push(format!(
                    "equalizer=f={freq}:width_type=o:width=1.0:g={clamped:.2}"
                ));
            }
        }
    }
    if stereo.mono {
        filters.push("pan=stereo|c0=0.5*c0+0.5*c1|c1=0.5*c0+0.5*c1".to_owned());
    } else if stereo.balance != 0 {
        let pan = f32::from(stereo.balance.clamp(-100, 100)) / 100.0;
        filters.push(format!("stereotools=balance_out={pan:.3}"));
    }
    if reverb_amount > 0 {
        let delay = match reverb_room {
            reverb::RoomSize::Room => 28,
            reverb::RoomSize::Hall => 55,
            reverb::RoomSize::BigHall => 95,
        };
        let decay = (f32::from(reverb_amount.min(100)) / 100.0 * 0.6).clamp(0.05, 0.6);
        filters.push(format!("aecho=0.8:0.88:{delay}:{decay:.2}"));
    }
    if normalize != Normalize::Off {
        filters.push("dynaudnorm=f=150:g=15".to_owned());
    }
    if filters.is_empty() {
        String::new()
    } else {
        format!("lavfi=[{}]", filters.join(","))
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum RemoteState {
    #[default]
    Idle,
    Connecting,
    Playing,
    Failed(String),
}

pub enum AudioEvent {
    Started {
        generation: u64,
    },
    Finished {
        generation: u64,
    },
    Ending {
        generation: u64,
    },
    PrepareNext {
        generation: u64,
    },
    GaplessAdvanced {
        generation: u64,
    },
    Interrupted {
        generation: u64,
        at: Duration,
        failure: DownloadFailure,
    },
    Error(String),
}

static EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);

fn now_ms() -> u64 {
    EPOCH.elapsed().as_millis() as u64
}

#[derive(Default)]
pub struct AudioStatus {
    pub position_ms: AtomicU64,
    sampled_at: AtomicU64,
    pub duration_ms: AtomicU64,
    pub playing: AtomicBool,
    pub wanted_gen: AtomicU64,
    pub staged_gen: AtomicU64,
    started_gen: AtomicU64,
    stream_ms: AtomicU64,
    volume: AtomicU32,
    kept_volume: AtomicU64,
    normalize: AtomicU8,
    limit: Arc<AtomicBool>,
    norm_db: AtomicU32,
    log_volume: AtomicBool,
    level: AtomicU32,
    spectrum: spectrum::Bars,
    spectrum_on: AtomicBool,
    crossfade_ms: AtomicU32,
    crossfade_style: AtomicU32,
    pub stop_at_end: AtomicBool,
    gapless: AtomicBool,
    instant_pause: AtomicBool,
    skip_silence: AtomicBool,
    remote: Mutex<RemoteState>,
    dsp: Mutex<DspState>,
    eq: Arc<eq::EqParams>,
    stereo: Arc<stereo::StereoParams>,
    reverb: Arc<reverb::ReverbParams>,
    speed: Arc<tempo::Speed>,
}

impl AudioStatus {
    pub fn speed(&self) -> f32 {
        self.speed.get()
    }

    pub fn speed_arc(&self) -> Arc<tempo::Speed> {
        self.speed.clone()
    }

    pub fn position(&self) -> Duration {
        Duration::from_millis(self.position_ms.load(Ordering::Relaxed))
    }

    pub fn position_smooth(&self) -> Duration {
        let pos = self.position_ms.load(Ordering::Relaxed);
        if !self.playing.load(Ordering::Relaxed) {
            return Duration::from_millis(pos);
        }
        let age = now_ms()
            .saturating_sub(self.sampled_at.load(Ordering::Relaxed))
            .min(600);
        Duration::from_millis(pos + (age as f32 * self.speed()) as u64)
    }

    pub fn duration(&self) -> Option<Duration> {
        let d = self.duration_ms.load(Ordering::Relaxed);
        (d > 0).then(|| Duration::from_millis(d))
    }

    pub fn started(&self, generation: u64) -> bool {
        self.started_gen.load(Ordering::Acquire) == generation
            && self.playing.load(Ordering::Relaxed)
    }

    pub fn stream_duration(&self, generation: u64) -> Option<Duration> {
        if !self.started(generation) {
            return None;
        }
        let d = self.stream_ms.load(Ordering::Relaxed);
        (d > 0).then(|| Duration::from_millis(d))
    }

    pub fn lyric_latency(&self) -> Duration {
        Duration::ZERO
    }

    fn kept(&self) -> Option<f32> {
        let v = self.kept_volume.load(Ordering::Relaxed);
        (v != 0).then(|| f32::from_bits(v as u32))
    }

    fn keep(&self, v: Option<f32>) {
        self.kept_volume.store(
            v.map_or(0, |v| 1 << 32 | u64::from(v.to_bits())),
            Ordering::Relaxed,
        );
    }

    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }

    pub fn spectrum(&self) -> [f32; spectrum::BARS] {
        std::array::from_fn(|i| f32::from_bits(self.spectrum[i].load(Ordering::Relaxed)))
    }

    fn set_position(&self, ms: u64) {
        self.position_ms.store(ms, Ordering::Relaxed);
        self.sampled_at.store(now_ms(), Ordering::Relaxed);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum CrossfadeStyle {
    #[default]
    Linear = 0,
    Smooth = 1 << 29,
    BassSwap = 1 << 30,
}

impl CrossfadeStyle {
    pub const ALL: [Self; 3] = [Self::Linear, Self::Smooth, Self::BassSwap];

    pub fn label(self) -> &'static str {
        match self {
            Self::Linear => crate::tr!("settings-crossfade-linear"),
            Self::Smooth => crate::tr!("settings-crossfade-smooth"),
            Self::BassSwap => crate::tr!("settings-crossfade-bass-swap"),
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Linear => "linear",
            Self::Smooth => "smooth",
            Self::BassSwap => "bass-swap",
        }
    }

    pub fn from_key(key: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|style| style.key() == key)
            .unwrap_or_default()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Normalize {
    Off,
    #[default]
    Normal,
    Quiet,
}

impl Normalize {
    pub const ALL: [Self; 3] = [Self::Off, Self::Normal, Self::Quiet];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => crate::tr!("ui-off"),
            Self::Normal => crate::tr!("ui-normal"),
            Self::Quiet => crate::tr!("ui-quiet"),
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Off => "0",
            Self::Normal => "1",
            Self::Quiet => "quiet",
        }
    }

    pub fn from_key(key: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|l| l.key() == key)
            .unwrap_or_default()
    }
}

#[derive(Clone, PartialEq)]
pub struct OutputDevice {
    pub id: String,
    pub name: String,
}

static ACTIVE_AUDIO_TX: OnceLock<Mutex<Option<Sender<AudioCmd>>>> = OnceLock::new();

pub fn output_devices(_picked: Option<&str>) -> Vec<OutputDevice> {
    let Some(tx) = ACTIVE_AUDIO_TX
        .get()
        .and_then(|m| m.lock().ok().and_then(|g| g.clone()))
    else {
        return Vec::new();
    };
    let (reply_tx, reply_rx) = unbounded();
    if tx.send(AudioCmd::ListDevices(reply_tx)).is_err() {
        return Vec::new();
    }
    reply_rx
        .recv_timeout(Duration::from_millis(700))
        .unwrap_or_default()
}

#[derive(Clone)]
pub struct AudioHandle {
    tx: Sender<AudioCmd>,
    pub status: Arc<AudioStatus>,
}

impl AudioHandle {
    pub fn send(&self, cmd: AudioCmd) {
        let _ = self.tx.send(cmd);
    }

    pub fn volume(&self) -> f32 {
        f32::from_bits(self.status.volume.load(Ordering::Relaxed))
    }

    pub fn remote_state(&self) -> RemoteState {
        self.status.remote.lock().unwrap().clone()
    }

    pub fn own_volume(&self) -> f32 {
        self.status.kept().unwrap_or_else(|| self.volume())
    }

    pub fn set_normalize(&self, level: Normalize) {
        self.status.normalize.store(level as u8, Ordering::Relaxed);
        self.status
            .limit
            .store(level != Normalize::Off, Ordering::Relaxed);
        if let Ok(mut d) = self.status.dsp.lock() {
            d.normalize = level;
        }
        self.send(AudioCmd::SyncDsp);
    }

    pub fn normalization(&self) -> Option<f32> {
        Some(f32::from_bits(self.status.norm_db.load(Ordering::Relaxed))).filter(|d| !d.is_nan())
    }

    pub fn set_log_volume(&self, on: bool) {
        if self.status.log_volume.swap(on, Ordering::Relaxed) != on {
            let moved = |v: f32| if on { v.cbrt() } else { v.powi(3) };
            match self.status.kept() {
                Some(v) => self.status.keep(Some(moved(v))),
                None => self
                    .status
                    .volume
                    .store(moved(self.volume()).to_bits(), Ordering::Relaxed),
            }
            self.send(AudioCmd::Volume(self.volume()));
        }
    }

    pub fn set_crossfade(&self, secs: u32) {
        self.status
            .crossfade_ms
            .store(secs * 1000, Ordering::Relaxed);
    }

    pub fn set_crossfade_style(&self, style: CrossfadeStyle) {
        self.status
            .crossfade_style
            .store(style as u32, Ordering::Relaxed);
    }

    pub fn set_gapless(&self, on: bool) {
        self.status.gapless.store(on, Ordering::Relaxed);
    }

    pub fn set_spectrum(&self, on: bool) {
        self.status.spectrum_on.store(on, Ordering::Relaxed);
    }

    pub fn set_pause_fade(&self, on: bool) {
        self.status.instant_pause.store(!on, Ordering::Relaxed);
    }

    pub fn set_skip_silence(&self, on: bool) {
        self.status.skip_silence.store(on, Ordering::Relaxed);
    }

    pub fn set_volume(&self, v: f32) {
        self.status.volume.store(v.to_bits(), Ordering::Relaxed);
        self.send(AudioCmd::Volume(v));
    }

    pub fn set_eq(&self, on: bool, gains: &eq::Gains, no_clip: bool) {
        self.status.eq.set(on, gains, no_clip);
        if let Ok(mut d) = self.status.dsp.lock() {
            d.eq_on = on;
            d.eq_gains = *gains;
            d.eq_no_clip = no_clip;
        }
        self.send(AudioCmd::SyncDsp);
    }

    pub fn set_stereo(&self, s: stereo::Settings) {
        self.status.stereo.set(s);
        if let Ok(mut d) = self.status.dsp.lock() {
            d.stereo = s;
        }
        self.send(AudioCmd::SyncDsp);
    }

    pub fn set_reverb(&self, amount: u8, room: reverb::RoomSize) {
        self.status.reverb.set(amount, room);
        if let Ok(mut d) = self.status.dsp.lock() {
            d.reverb_amount = amount;
            d.reverb_room = room;
        }
        self.send(AudioCmd::SyncDsp);
    }

    pub fn set_speed(&self, speed: f32) {
        self.status.speed.set(speed);
        if let Ok(mut d) = self.status.dsp.lock() {
            d.speed = self.status.speed.get();
        }
        self.send(AudioCmd::SyncDsp);
    }

    pub fn set_keep_pitch(&self, on: bool) {
        self.status.speed.set_keep_pitch(on);
        if let Ok(mut d) = self.status.dsp.lock() {
            d.keep_pitch = on;
        }
        self.send(AudioCmd::SyncDsp);
    }

    pub fn set_pitch(&self, semitones: i32) {
        self.status.speed.set_pitch(semitones);
    }
}

/// Maps the UI volume slider (`0.0..=1.0`) to `libmpv`'s `0..=100` `volume` property.
///
/// `libmpv` already applies a perceptual cubic curve (`gain = (vol / 100)^3`) internally, so:
/// - When `log_volume` is enabled (default), send `slider * 100` directly instead of cubing twice.
/// - When `log_volume` is disabled (linear amplitude), send `slider.cbrt() * 100` so `libmpv`'s
///   cubic curve cancels out to linear amplitude `slider` and toggling `log_volume` stays continuous.
fn mpv_volume(status: &AudioStatus, slider: f32) -> u8 {
    let clamped = slider.clamp(0.0, 1.0);
    let mpv_norm = if status.log_volume.load(Ordering::Relaxed) {
        clamped
    } else {
        clamped.cbrt()
    };
    (mpv_norm * 100.0).round().clamp(0.0, 100.0) as u8
}

pub fn shared_stream_client() -> Arc<InnerTubeStreamClient<WinHttpTransport>> {
    static CLIENT: OnceLock<Arc<InnerTubeStreamClient<WinHttpTransport>>> = OnceLock::new();
    Arc::clone(CLIENT.get_or_init(|| Arc::new(InnerTubeStreamClient::new())))
}

fn build_fast_resolve_backend(config: &PlayerConfig) -> Arc<dyn ResolveBackend> {
    type CookieFileSig = (PathBuf, Option<SystemTime>, u64);

    struct InnerTubeResolveBackend {
        client: Arc<InnerTubeStreamClient<WinHttpTransport>>,
        cookie_sig: Mutex<Option<CookieFileSig>>,
    }

    impl InnerTubeResolveBackend {
        fn sync_cookies(&self, cookie_file: Option<&Path>) {
            let next_sig: Option<CookieFileSig> = cookie_file.and_then(|p| {
                let meta = std::fs::metadata(p).ok()?;
                Some((p.to_path_buf(), meta.modified().ok(), meta.len()))
            });
            let mut guard = self.cookie_sig.lock().unwrap_or_else(|p| p.into_inner());
            if *guard == next_sig {
                return;
            }
            let auth = cookie_file.and_then(|p| {
                let text = std::fs::read_to_string(p).ok()?;
                AuthCookies::from_netscape_text(&text)
            });
            self.client.set_auth_cookies(auth);
            *guard = next_sig;
        }
    }

    impl ResolveBackend for InnerTubeResolveBackend {
        fn resolve_batch(
            &self,
            urls: &[String],
            mode: MediaMode,
            _prefer_hls: bool,
            cookie_file: Option<&Path>,
            on_resolved: &mut dyn FnMut(String, ResolvedStream),
        ) -> Result<(), String> {
            self.sync_cookies(cookie_file);
            let kind = match mode {
                MediaMode::Audio => StreamMediaKind::Audio,
                MediaMode::Video => StreamMediaKind::Video,
            };
            let now_unix = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);

            for url in urls {
                let Some(video_id) = extract_youtube_video_id(url) else {
                    continue;
                };
                match self.client.resolve_stream(&video_id, kind) {
                    Ok(direct) => {
                        let mut ttl = parse_stream_ttl(&direct.stream_url, now_unix);
                        if let Some(ref audio) = direct.audio_url {
                            ttl = ttl.min(parse_stream_ttl(audio, now_unix));
                        }
                        if let Some(exp_in) = direct.expires_in_secs {
                            let clamped = exp_in.saturating_sub(300).clamp(60, 7200);
                            ttl = ttl.min(Duration::from_secs(clamped));
                        }
                        let now = Instant::now();
                        let ready_at = stream_activation_delay(
                            &direct.stream_url,
                            direct.audio_url.as_deref(),
                        )
                        .map(|d| now + d);
                        let itag = direct.itag.or_else(|| {
                            extract_stream_itag(
                                direct.audio_url.as_deref().unwrap_or(&direct.stream_url),
                            )
                        });
                        on_resolved(
                            video_id,
                            ResolvedStream {
                                stream_url: direct.stream_url,
                                audio_url: direct.audio_url,
                                user_agent: Some(direct.user_agent),
                                duration_secs: direct.duration_secs,
                                expires_at: now + ttl,
                                ready_at,
                                source: Some(format!("innertube:{}", direct.client_name)),
                                itag,
                            },
                        );
                    }
                    Err(SourceError::RateLimited) => {
                        return Err("InnerTube rate limited (HTTP 429)".to_string());
                    }
                    Err(SourceError::BlockedByChallenge(msg)) => {
                        return Err(format!("InnerTube verification challenge detected: {msg}"));
                    }
                    Err(err) => {
                        log::debug!("InnerTube stream resolve missed {video_id} ({kind:?}): {err}");
                    }
                }
            }
            Ok(())
        }

        fn set_high_quality(&self, high_quality: bool) {
            self.client.set_high_quality(high_quality);
        }
    }

    let client = shared_stream_client();
    client.set_high_quality(config.high_quality);
    let primary: Arc<dyn ResolveBackend> = Arc::new(InnerTubeResolveBackend {
        client,
        cookie_sig: Mutex::new(None),
    });
    let fallback: Arc<dyn ResolveBackend> = Arc::new(YtDlpBackend::new(
        config.yt_dlp_path.clone(),
        config.js_runtime.clone(),
        config.cache_dir.clone(),
    ));
    Arc::new(ChainedResolveBackend::new(primary, fallback))
}

fn should_accept_position(pos_s: f64, guard: Option<(Duration, Duration)>) -> bool {
    match guard {
        Some((target, elapsed)) => {
            let reached = (pos_s - target.as_secs_f64()).abs() <= 1.5;
            let expired = elapsed >= Duration::from_millis(2000);
            reached || expired
        }
        None => true,
    }
}

fn sync_stream_client_cookies(cookie_file: Option<&Path>) {
    let auth = cookie_file.and_then(|p| {
        let text = std::fs::read_to_string(p).ok()?;
        AuthCookies::from_netscape_text(&text)
    });
    shared_stream_client().set_auth_cookies(auth);
}

#[allow(clippy::too_many_arguments)]
fn ensure_mpv_fallback<'a>(
    slot: &'a mut Option<(PlayerHandle, std::sync::mpsc::Receiver<PlayerEvent>)>,
    config: &PlayerConfig,
    st: &AudioStatus,
    events: &Sender<AudioEvent>,
    wake: &Arc<dyn Fn() + Send + Sync>,
    high_quality: bool,
) -> Option<&'a mut (PlayerHandle, std::sync::mpsc::Receiver<PlayerEvent>)> {
    if slot.is_none() {
        let mut cfg = config.clone();
        cfg.initial_volume = mpv_volume(st, f32::from_bits(st.volume.load(Ordering::Relaxed)));
        let resolve_backend = build_fast_resolve_backend(&cfg);
        match PlayerHandle::spawn_with_backend(cfg, resolve_backend) {
            Ok((player, rx)) => {
                let _ = player.set_high_quality(high_quality);
                if let Ok(d) = st.dsp.lock() {
                    let af = build_mpv_af(
                        d.eq_on,
                        &d.eq_gains,
                        d.eq_no_clip,
                        d.stereo,
                        d.reverb_amount,
                        d.reverb_room,
                        d.normalize,
                    );
                    if !af.is_empty() {
                        let _ = player.set_audio_filter(af);
                    }
                    let _ = player.set_playback_speed(f64::from(d.speed), d.keep_pitch);
                }
                *slot = Some((player, rx));
            }
            Err(e) => {
                let _ = events.send(AudioEvent::Error(format!("mpv fallback init failed: {e}")));
                wake();
                return None;
            }
        }
    }
    slot.as_mut()
}

pub fn spawn(
    volume: f32,
    log_volume: bool,
    device: Destination,
    events: Sender<AudioEvent>,
    wake: impl Fn() + Send + Sync + 'static,
) -> AudioHandle {
    let (tx, rx) = unbounded();
    if let Ok(mut slot) = ACTIVE_AUDIO_TX.get_or_init(|| Mutex::new(None)).lock() {
        *slot = Some(tx.clone());
    }
    let status = Arc::new(AudioStatus::default());
    status.volume.store(volume.to_bits(), Ordering::Relaxed);
    status.norm_db.store(f32::NAN.to_bits(), Ordering::Relaxed);
    status.log_volume.store(log_volume, Ordering::Relaxed);
    let st = status.clone();
    let wake_arc: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);

    std::thread::Builder::new()
        .name("yourust-audio".into())
        .spawn(move || {
            let bundled_yt_dlp = std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|d| d.join("yt-dlp.exe")))
                .filter(|p| p.exists());
            let initial_audio_device = match &device {
                Destination::Local(Some(id)) if !id.trim().is_empty() => Some(id.clone()),
                _ => None,
            };
            let mut config = PlayerConfig {
                initial_volume: mpv_volume(&st, volume),
                yt_dlp_path: bundled_yt_dlp,
                audio_only: true,
                initial_audio_device: initial_audio_device.clone(),
                cache_dir: Some(crate::data_dir().join("ytdlp-cache")),
                enable_prefetch: true,
                ..Default::default()
            };
            let paths = yourust_platform::AppPaths::from_env().ok();
            let temp_cookie_guard = paths.and_then(|p| {
                let store = yourust_platform::SessionStore::new(&p.data_dir);
                if let Ok(Some((netscape, _))) = store.load_netscape_cookies() {
                    yourust_platform::TempCookieFile::create(&p.data_dir, &netscape).ok()
                } else {
                    None
                }
            });
            config.cookie_file = temp_cookie_guard.as_ref().map(|c| c.path().to_path_buf());
            sync_stream_client_cookies(config.cookie_file.as_deref());

            // Dedicated single-thread background prefetcher warming fMP4 audio+video caches.
            let (prefetch_tx, prefetch_rx) = unbounded::<Vec<String>>();
            let _prefetch_thread = std::thread::Builder::new()
                .name("yourust-audio-prefetch".into())
                .spawn(move || {
                    let client = shared_stream_client();
                    while let Ok(urls) = prefetch_rx.recv() {
                        for url in urls.into_iter().take(2) {
                            let id = extract_youtube_video_id(&url).unwrap_or(url);
                            if !id.trim().is_empty() {
                                let _ = client.resolve_audio_fmp4(&id);
                            }
                        }
                    }
                });

            #[cfg(windows)]
            let native = match native::NativeAudioEngine::spawn(
                Arc::clone(&st),
                events.clone(),
                Arc::clone(&wake_arc),
                initial_audio_device,
            ) {
                Ok(engine) => Some(engine),
                Err(err) => {
                    warn!("Native WASAPI/MF engine failed to init ({err}); will use libmpv2");
                    None
                }
            };

            let mut mpv: Option<(PlayerHandle, std::sync::mpsc::Receiver<PlayerEvent>)> = None;
            let mut using_mpv_for_track = native.as_ref().is_none_or(|e| !e.is_healthy());
            let mut high_quality = shared_stream_client().high_quality();

            let mut active_gen: u64 = 0;
            let mut started_emitted = false;
            let mut seek_guard: Option<(Duration, Instant)> = None;
            let mut sleep_at: Option<Instant> = None;
            let mut pending_cmd: Option<AudioCmd> = None;

            loop {
                while let Some(cmd) = pending_cmd.take().or_else(|| rx.try_recv().ok()) {
                    match cmd {
                        AudioCmd::PlayTrack {
                            generation,
                            video_id,
                            title,
                            at,
                        } => {
                            active_gen = generation;
                            started_emitted = false;
                            seek_guard = (!at.is_zero()).then(|| (at, Instant::now()));
                            st.wanted_gen.store(generation, Ordering::Release);
                            st.set_position(at.as_millis() as u64);
                            st.playing.store(false, Ordering::Relaxed);

                            #[cfg(windows)]
                            if let Some(ref engine) = native
                                && engine.is_healthy()
                            {
                                using_mpv_for_track = false;
                                if let Some((player, _)) = mpv.as_ref() {
                                    let _ = player.stop();
                                }
                                engine.play(generation, video_id, title, at);
                                continue;
                            }

                            using_mpv_for_track = true;
                            if let Some((player, _)) = ensure_mpv_fallback(
                                &mut mpv,
                                &config,
                                &st,
                                &events,
                                &wake_arc,
                                high_quality,
                            ) {
                                let url = format!("https://music.youtube.com/watch?v={video_id}");
                                let item =
                                    QueueItem::from_url(url).with_id(video_id).with_title(title);
                                let start_secs = (!at.is_zero()).then(|| at.as_secs_f64());
                                if let Err(e) = player.play_track_at(item, start_secs) {
                                    let _ = events.send(AudioEvent::Error(e.to_string()));
                                    wake_arc();
                                }
                            }
                        }
                        AudioCmd::Prefetch(urls) => {
                            let _ = prefetch_tx.send(urls.clone());
                            if let Some((player, _)) = mpv.as_ref() {
                                let _ = player.prefetch_urls(urls);
                            }
                        }
                        AudioCmd::SetCookieFile(path) => {
                            config.cookie_file = path.clone();
                            sync_stream_client_cookies(config.cookie_file.as_deref());
                            if let Some((player, _)) = mpv.as_ref() {
                                let _ = player.set_cookie_file(path);
                            }
                        }
                        AudioCmd::SetHighQuality(on) => {
                            high_quality = on;
                            shared_stream_client().set_high_quality(on);
                            if let Some((player, _)) = mpv.as_ref() {
                                let _ = player.set_high_quality(on);
                            }
                        }
                        AudioCmd::Pause => {
                            st.playing.store(false, Ordering::Relaxed);
                            if using_mpv_for_track {
                                if let Some((player, _)) = mpv.as_ref() {
                                    let _ = player.pause();
                                }
                            } else {
                                #[cfg(windows)]
                                if let Some(ref engine) = native {
                                    engine.pause();
                                }
                            }
                            wake_arc();
                        }
                        AudioCmd::Resume => {
                            st.set_position(st.position_ms.load(Ordering::Relaxed));
                            if using_mpv_for_track {
                                if let Some((player, _)) = mpv.as_ref() {
                                    let _ = player.resume();
                                }
                            } else {
                                st.playing.store(true, Ordering::Relaxed);
                                #[cfg(windows)]
                                if let Some(ref engine) = native {
                                    engine.resume();
                                }
                            }
                            wake_arc();
                        }
                        AudioCmd::Stop | AudioCmd::Handoff => {
                            active_gen = 0;
                            seek_guard = None;
                            st.playing.store(false, Ordering::Relaxed);
                            #[cfg(windows)]
                            if let Some(ref engine) = native {
                                engine.stop();
                            }
                            if let Some((player, _)) = mpv.as_ref() {
                                let _ = player.stop();
                            }
                            wake_arc();
                        }
                        AudioCmd::Seek(at) => {
                            seek_guard = Some((at, Instant::now()));
                            st.set_position(at.as_millis() as u64);
                            if using_mpv_for_track {
                                if let Some((player, _)) = mpv.as_ref() {
                                    let _ = player.seek_absolute(at.as_secs_f64());
                                }
                            } else {
                                #[cfg(windows)]
                                if let Some(ref engine) = native {
                                    engine.seek(active_gen, at);
                                }
                            }
                            wake_arc();
                        }
                        AudioCmd::SeekLive { pos, at } => {
                            let target = pos + at.elapsed();
                            seek_guard = Some((target, Instant::now()));
                            st.set_position(target.as_millis() as u64);
                            if using_mpv_for_track {
                                if let Some((player, _)) = mpv.as_ref() {
                                    let _ = player.seek_absolute(target.as_secs_f64());
                                }
                            } else {
                                #[cfg(windows)]
                                if let Some(ref engine) = native {
                                    engine.seek(active_gen, target);
                                }
                            }
                            wake_arc();
                        }
                        AudioCmd::Volume(v) => {
                            if let Some((player, _)) = mpv.as_ref() {
                                let _ = player.set_volume(mpv_volume(&st, v));
                            }
                        }
                        AudioCmd::SleepAt(at) => {
                            sleep_at = at;
                        }
                        AudioCmd::SyncDsp => {
                            if let Some((player, _)) = mpv.as_ref()
                                && let Ok(d) = st.dsp.lock()
                            {
                                let af = build_mpv_af(
                                    d.eq_on,
                                    &d.eq_gains,
                                    d.eq_no_clip,
                                    d.stereo,
                                    d.reverb_amount,
                                    d.reverb_room,
                                    d.normalize,
                                );
                                let _ = player.set_audio_filter(af);
                                let _ = player.set_playback_speed(f64::from(d.speed), d.keep_pitch);
                            }
                        }
                        AudioCmd::SetDestination(dest) => match dest {
                            Destination::Local(dev) => {
                                let cleaned = dev.filter(|s| !s.trim().is_empty());
                                config.initial_audio_device = cleaned.clone();
                                #[cfg(windows)]
                                if let Some(ref engine) = native {
                                    engine.set_device(cleaned.clone());
                                }
                                if let Some((player, _)) = mpv.as_ref() {
                                    let _ = player.set_audio_device(cleaned);
                                }
                            }
                            Destination::Remote { .. } => {}
                        },
                        AudioCmd::ListDevices(reply) => {
                            #[cfg(windows)]
                            {
                                let _ = reply.send(wasapi::list_wasapi_devices());
                            }
                            #[cfg(not(windows))]
                            {
                                let devices = mpv
                                    .as_ref()
                                    .map(|(player, _)| {
                                        player
                                            .list_audio_devices()
                                            .into_iter()
                                            .map(|d| OutputDevice {
                                                id: d.id,
                                                name: d.name,
                                            })
                                            .collect()
                                    })
                                    .unwrap_or_default();
                                let _ = reply.send(devices);
                            }
                        }
                        AudioCmd::ClearNext | AudioCmd::Warm => {}
                    }
                }

                #[cfg(windows)]
                if let Some(ref engine) = native {
                    while let Ok(ev) = engine.fallback_rx.try_recv() {
                        match ev {
                            native::NativeEngineEvent::FallbackToMpv {
                                generation,
                                video_id,
                                title,
                                at,
                                reason,
                            } => {
                                if generation == active_gen && generation != 0 {
                                    warn!(
                                        "native audio fallback -> libmpv2 for {video_id}: {reason}"
                                    );
                                    using_mpv_for_track = true;
                                    if let Some((player, _)) = ensure_mpv_fallback(
                                        &mut mpv,
                                        &config,
                                        &st,
                                        &events,
                                        &wake_arc,
                                        high_quality,
                                    ) {
                                        let url =
                                            format!("https://music.youtube.com/watch?v={video_id}");
                                        let item = QueueItem::from_url(url)
                                            .with_id(video_id)
                                            .with_title(title);
                                        let start_secs = (!at.is_zero()).then(|| at.as_secs_f64());
                                        if let Err(e) = player.play_track_at(item, start_secs) {
                                            let _ = events.send(AudioEvent::Error(e.to_string()));
                                            wake_arc();
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                if let Some((_, ref player_rx)) = mpv {
                    while let Ok(ev) = player_rx.try_recv() {
                        if !using_mpv_for_track {
                            continue;
                        }
                        match ev {
                            PlayerEvent::StateChanged(PlaybackState::Playing) => {
                                st.playing.store(true, Ordering::Relaxed);
                                if active_gen != 0 {
                                    st.started_gen.store(active_gen, Ordering::Release);
                                    if !started_emitted {
                                        started_emitted = true;
                                        let _ = events.send(AudioEvent::Started {
                                            generation: active_gen,
                                        });
                                    }
                                }
                                wake_arc();
                            }
                            PlayerEvent::StateChanged(
                                PlaybackState::Paused | PlaybackState::Stopped,
                            ) => {
                                st.playing.store(false, Ordering::Relaxed);
                                wake_arc();
                            }
                            PlayerEvent::StateChanged(PlaybackState::Buffering) => {}
                            PlayerEvent::TrackStarted { duration_secs, .. } => {
                                if let Some(d) = duration_secs.filter(|d| *d > 0.0) {
                                    let ms = (d * 1000.0) as u64;
                                    st.stream_ms.store(ms, Ordering::Relaxed);
                                    st.duration_ms.store(ms, Ordering::Relaxed);
                                }
                                wake_arc();
                            }
                            PlayerEvent::Position {
                                position_secs,
                                duration_secs,
                            } => {
                                let pos_s = position_secs.max(0.0);
                                if let Some((target, guard_at)) = seek_guard {
                                    if should_accept_position(
                                        pos_s,
                                        Some((target, guard_at.elapsed())),
                                    ) {
                                        seek_guard = None;
                                        st.set_position((pos_s * 1000.0) as u64);
                                    }
                                } else {
                                    st.set_position((pos_s * 1000.0) as u64);
                                }
                                if let Some(d) = duration_secs.filter(|d| *d > 0.0) {
                                    let ms = (d * 1000.0) as u64;
                                    st.stream_ms.store(ms, Ordering::Relaxed);
                                    st.duration_ms.store(ms, Ordering::Relaxed);
                                }
                                wake_arc();
                            }
                            PlayerEvent::TrackEnded { reason, .. } => {
                                st.playing.store(false, Ordering::Relaxed);
                                if active_gen != 0 && reason == EndReason::Eof {
                                    let generation = active_gen;
                                    active_gen = 0;
                                    let _ = events.send(AudioEvent::Finished { generation });
                                }
                                wake_arc();
                            }
                            PlayerEvent::Error(err) => {
                                st.playing.store(false, Ordering::Relaxed);
                                let _ = events.send(AudioEvent::Error(err));
                                wake_arc();
                            }
                            PlayerEvent::VolumeChanged(_)
                            | PlayerEvent::QueueChanged { .. }
                            | PlayerEvent::QueueRetained { .. }
                            | PlayerEvent::RepeatOnceConsumed
                            | PlayerEvent::StreamResolved { .. }
                            | PlayerEvent::MediaModeChanged(_) => {}
                        }
                    }
                }

                if let Some(at) = sleep_at
                    && Instant::now() >= at
                {
                    sleep_at = None;
                    st.playing.store(false, Ordering::Relaxed);
                    if using_mpv_for_track {
                        if let Some((player, _)) = mpv.as_ref() {
                            let _ = player.pause();
                        }
                    } else {
                        #[cfg(windows)]
                        if let Some(ref engine) = native {
                            engine.pause();
                        }
                    }
                    wake_arc();
                }

                let wait = if st.playing.load(Ordering::Relaxed) || active_gen != 0 {
                    Duration::from_millis(20)
                } else {
                    Duration::from_millis(120)
                };
                match rx.recv_timeout(wait) {
                    Ok(cmd) => pending_cmd = Some(cmd),
                    Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                    Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                }
            }
        })
        .expect("spawn audio thread");

    AudioHandle { tx, status }
}

#[cfg(test)]
mod dsp_tests {
    use super::*;

    #[test]
    fn builds_empty_filter_when_neutral() {
        let af = build_mpv_af(
            false,
            &[0.0; 10],
            true,
            stereo::Settings::default(),
            0,
            reverb::RoomSize::Room,
            Normalize::Off,
        );
        assert!(af.is_empty());
    }

    #[test]
    fn builds_eq_with_no_clip_stereo_reverb_and_normalize() {
        let mut gains = [0.0; 10];
        gains[0] = 6.0;
        gains[1] = 5.0;
        let af = build_mpv_af(
            true,
            &gains,
            true,
            stereo::Settings {
                crossfeed: stereo::Crossfeed::Off,
                mono: false,
                balance: -50,
            },
            50,
            reverb::RoomSize::Hall,
            Normalize::Quiet,
        );
        assert!(af.starts_with("lavfi=["));
        assert!(af.contains("volume=-6.00dB"));
        assert!(af.contains("equalizer=f=31.25:width_type=o:width=1.0:g=6.00"));
        assert!(af.contains("equalizer=f=62.5:width_type=o:width=1.0:g=5.00"));
        assert!(af.contains("stereotools=balance_out=-0.500"));
        assert!(af.contains("aecho=0.8:0.88:55:0.30"));
        assert!(af.contains("dynaudnorm=f=150:g=15"));
    }

    #[test]
    fn mpv_volume_avoids_double_cubic_curve_and_preserves_loudness_on_toggle() {
        let status = AudioStatus::default();
        status.log_volume.store(true, Ordering::Relaxed);
        assert_eq!(mpv_volume(&status, 0.0), 0);
        assert_eq!(mpv_volume(&status, 0.25), 25);
        assert_eq!(mpv_volume(&status, 0.50), 50);
        assert_eq!(mpv_volume(&status, 1.0), 100);

        status.log_volume.store(false, Ordering::Relaxed);
        assert_eq!(mpv_volume(&status, 0.0), 0);
        assert_eq!(mpv_volume(&status, 0.125), 50);
        assert_eq!(mpv_volume(&status, 0.50), 79);
        assert_eq!(mpv_volume(&status, 1.0), 100);

        // Toggling log_volume transforms slider (`powi(3)` / `cbrt`) and keeps identical mpv loudness.
        let linear_slider = 0.50_f32.powi(3);
        assert_eq!(mpv_volume(&status, linear_slider), 50);
        status.log_volume.store(true, Ordering::Relaxed);
        assert_eq!(mpv_volume(&status, linear_slider.cbrt()), 50);
    }

    #[test]
    fn seek_guard_rejects_stale_pre_seek_positions_and_accepts_target_or_timeout() {
        let target = Duration::from_secs_f64(607.8);
        assert!(!should_accept_position(
            100.1,
            Some((target, Duration::from_millis(100))),
        ));
        assert!(should_accept_position(
            607.9,
            Some((target, Duration::from_millis(100))),
        ));
        assert!(should_accept_position(
            600.0,
            Some((target, Duration::from_millis(2100))),
        ));
        assert!(should_accept_position(12.0, None));
    }
}
