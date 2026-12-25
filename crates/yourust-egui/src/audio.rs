//! Native Windows Media Foundation AAC + WASAPI audio engine.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crossbeam_channel::{Sender, unbounded};
use log::warn;
use yourust_source::{AuthCookies, InnerTubeStreamClient, WinHttpTransport};

use crate::destination::Destination;
use crate::stream::DownloadFailure;

pub mod eq;
pub mod limiter;
#[cfg(windows)]
pub(crate) mod mf_audio;
#[cfg(windows)]
mod native;
#[cfg(windows)]
pub(crate) use native::append_range_query as native_append_range_query;
#[cfg(not(windows))]
pub(crate) fn native_append_range_query(url: &str, from: u64, to: u64) -> String {
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}range={from}-{to}")
}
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
    ClearCache,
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
        if !on {
            for bar in &self.status.spectrum {
                bar.store(0, Ordering::Relaxed);
            }
        }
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

pub fn shared_stream_client() -> Arc<InnerTubeStreamClient<WinHttpTransport>> {
    static CLIENT: OnceLock<Arc<InnerTubeStreamClient<WinHttpTransport>>> = OnceLock::new();
    Arc::clone(CLIENT.get_or_init(|| Arc::new(InnerTubeStreamClient::new())))
}

fn is_youtube_id(s: &str) -> bool {
    s.len() == 11
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn extract_youtube_video_id(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if is_youtube_id(trimmed) {
        return Some(trimmed.to_owned());
    }
    let without_frag = trimmed.split('#').next().unwrap_or(trimmed);
    if let Some((_, query)) = without_frag.split_once('?') {
        for kv in query.split('&') {
            if let Some(v) = kv.strip_prefix("v=") {
                let candidate = v.split('&').next().unwrap_or(v);
                if is_youtube_id(candidate) {
                    return Some(candidate.to_owned());
                }
            }
        }
    }
    let path = without_frag.split('?').next().unwrap_or(without_frag);
    for marker in ["youtu.be/", "/embed/", "/shorts/"] {
        if let Some((_, rest)) = path.split_once(marker) {
            let candidate = rest.split('/').next().unwrap_or(rest);
            if is_youtube_id(candidate) {
                return Some(candidate.to_owned());
            }
        }
    }
    None
}

fn sync_stream_client_cookies(cookie_file: Option<&Path>) {
    let auth = cookie_file.and_then(|p| {
        let text = std::fs::read_to_string(p).ok()?;
        AuthCookies::from_netscape_text(&text)
    });
    shared_stream_client().set_auth_cookies(auth);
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
            let initial_audio_device = match &device {
                Destination::Local(Some(id)) if !id.trim().is_empty() => Some(id.clone()),
                _ => None,
            };
            let paths = yourust_platform::AppPaths::from_env().ok();
            if let Some(ref p) = paths {
                shared_stream_client().set_js_cache_dir(Some(p.cache_dir.join("player-js")));
            }
            shared_stream_client()
                .set_page_id(crate::backend::load_saved_page_id(&crate::data_dir()));
            let temp_cookie_guard = paths.and_then(|p| {
                let store = yourust_platform::SessionStore::new(&p.data_dir);
                if let Ok(Some((netscape, _))) = store.load_netscape_cookies() {
                    yourust_platform::TempCookieFile::create(&p.data_dir, &netscape).ok()
                } else {
                    None
                }
            });
            sync_stream_client_cookies(temp_cookie_guard.as_ref().map(|c| c.path()));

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
                    warn!("Native WASAPI/MF engine failed to init: {err}");
                    None
                }
            };
            #[cfg(not(windows))]
            let _ = initial_audio_device;

            let mut active_gen: u64 = 0;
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
                            st.wanted_gen.store(generation, Ordering::Release);
                            st.set_position(at.as_millis() as u64);
                            st.playing.store(false, Ordering::Relaxed);

                            #[cfg(windows)]
                            if let Some(ref engine) = native
                                && engine.is_healthy()
                            {
                                engine.play(generation, video_id, title, at);
                                continue;
                            }

                            #[cfg(not(windows))]
                            let _ = (video_id, title);

                            let _ = events.send(AudioEvent::Error(
                                "Native WASAPI/Media Foundation audio engine is unavailable"
                                    .to_owned(),
                            ));
                            wake_arc();
                        }
                        AudioCmd::Prefetch(urls) => {
                            let _ = prefetch_tx.send(urls);
                        }
                        AudioCmd::SetCookieFile(path) => {
                            sync_stream_client_cookies(path.as_deref());
                            #[cfg(windows)]
                            if let Some(ref engine) = native {
                                engine.clear_cache();
                            }
                        }
                        AudioCmd::SetHighQuality(on) => {
                            shared_stream_client().set_high_quality(on);
                            #[cfg(windows)]
                            if let Some(ref engine) = native {
                                engine.clear_cache();
                            }
                        }
                        AudioCmd::ClearCache =>
                        {
                            #[cfg(windows)]
                            if let Some(ref engine) = native {
                                engine.clear_cache();
                            }
                        }
                        AudioCmd::Pause => {
                            st.playing.store(false, Ordering::Relaxed);
                            #[cfg(windows)]
                            if let Some(ref engine) = native {
                                engine.pause();
                            }
                            wake_arc();
                        }
                        AudioCmd::Resume => {
                            st.set_position(st.position_ms.load(Ordering::Relaxed));
                            st.playing.store(true, Ordering::Relaxed);
                            #[cfg(windows)]
                            if let Some(ref engine) = native {
                                engine.resume();
                            }
                            wake_arc();
                        }
                        AudioCmd::Stop | AudioCmd::Handoff => {
                            active_gen = 0;
                            st.playing.store(false, Ordering::Relaxed);
                            #[cfg(windows)]
                            if let Some(ref engine) = native {
                                engine.stop();
                            }
                            wake_arc();
                        }
                        AudioCmd::Seek(at) => {
                            st.set_position(at.as_millis() as u64);
                            #[cfg(windows)]
                            if let Some(ref engine) = native {
                                engine.seek(active_gen, at);
                            }
                            wake_arc();
                        }
                        AudioCmd::SeekLive { pos, at } => {
                            let target = pos + at.elapsed();
                            st.set_position(target.as_millis() as u64);
                            #[cfg(windows)]
                            if let Some(ref engine) = native {
                                engine.seek(active_gen, target);
                            }
                            wake_arc();
                        }
                        AudioCmd::SleepAt(at) => {
                            sleep_at = at;
                        }
                        AudioCmd::SetDestination(dest) => {
                            if let Destination::Local(dev) = dest {
                                let cleaned = dev.filter(|s| !s.trim().is_empty());
                                #[cfg(windows)]
                                if let Some(ref engine) = native {
                                    engine.set_device(cleaned);
                                }
                                #[cfg(not(windows))]
                                let _ = cleaned;
                            }
                        }
                        AudioCmd::ListDevices(reply) => {
                            #[cfg(windows)]
                            {
                                let _ = reply.send(wasapi::list_wasapi_devices());
                            }
                            #[cfg(not(windows))]
                            {
                                let _ = reply.send(Vec::new());
                            }
                        }
                        AudioCmd::Volume(_)
                        | AudioCmd::SyncDsp
                        | AudioCmd::ClearNext
                        | AudioCmd::Warm => {}
                    }
                }

                #[cfg(windows)]
                if let Some(ref engine) = native {
                    while let Ok(ev) = engine.fallback_rx.try_recv() {
                        match ev {
                            native::NativeEngineEvent::Failed {
                                generation,
                                video_id,
                                reason,
                            } => {
                                if generation == active_gen && generation != 0 {
                                    warn!("native audio failed for {video_id}: {reason}");
                                    st.playing.store(false, Ordering::Relaxed);
                                    let _ = events.send(AudioEvent::Error(reason));
                                    wake_arc();
                                }
                            }
                        }
                    }
                }

                if let Some(at) = sleep_at
                    && Instant::now() >= at
                {
                    sleep_at = None;
                    st.playing.store(false, Ordering::Relaxed);
                    #[cfg(windows)]
                    if let Some(ref engine) = native {
                        engine.pause();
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
    fn extract_youtube_video_id_handles_urls_and_bare_ids() {
        assert_eq!(
            extract_youtube_video_id("w4nihuYVTW0").as_deref(),
            Some("w4nihuYVTW0")
        );
        assert_eq!(
            extract_youtube_video_id("https://music.youtube.com/watch?v=w4nihuYVTW0&list=RD1")
                .as_deref(),
            Some("w4nihuYVTW0")
        );
        assert_eq!(
            extract_youtube_video_id("https://youtu.be/1ICGsx2A-2w?t=42").as_deref(),
            Some("1ICGsx2A-2w")
        );
        assert_eq!(
            extract_youtube_video_id("https://www.youtube.com/embed/M83nVWOlQ0k").as_deref(),
            Some("M83nVWOlQ0k")
        );
        assert_eq!(extract_youtube_video_id("https://example.com/nope"), None);
        assert_eq!(extract_youtube_video_id("too_short"), None);
    }

    #[test]
    fn audio_status_position_and_volume_roundtrip() {
        let status = AudioStatus::default();
        status.volume.store(0.65f32.to_bits(), Ordering::Relaxed);
        status.set_position(12_345);
        assert_eq!(status.position_ms.load(Ordering::Relaxed), 12_345);
        assert!((f32::from_bits(status.volume.load(Ordering::Relaxed)) - 0.65).abs() < 1e-6);
    }
}
