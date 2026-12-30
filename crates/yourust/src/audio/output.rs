//! Cross-platform audio output built on `rodio` + `cpal` running the full live Rust DSP chain:
//! `eq` -> `stereo` -> `reverb` -> `tempo` -> `limiter` (+ `norm`) -> `spectrum`.

use std::collections::VecDeque;
use std::num::NonZeroU16;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;
use cpal::traits::{DeviceTrait, HostTrait};
use cpal::{Device, DeviceId};
use crossbeam_channel::Sender;
use log::{debug, info, warn};
use rodio::source::Source;
use rodio::{DeviceSinkBuilder, MixerDeviceSink};

use super::eq::Eq;
use super::limiter::Limiter;
use super::reverb::Reverb;
use super::spectrum::Spectrum;
use super::stereo::Stereo;
use super::tempo::Tempo;
use super::{AudioEvent, AudioStatus, Normalize, OutputDevice};

const DEFAULT_OUT_RATE: u32 = 48_000;
/// ~4 seconds of stereo f32 PCM max queued in the ring.
const RING_MAX_FRAMES_SECS: usize = 4;
/// Drop the hardware audio sink after this long idle so `cpal` consumes ~0% CPU.
const IDLE_CLOSE_AFTER: Duration = Duration::from_secs(2);

/// Enumerates active audio output devices across Windows, Linux, and macOS via `cpal`.
pub(crate) fn list_output_devices() -> Vec<OutputDevice> {
    let host = cpal::default_host();
    let Ok(devices) = host.output_devices() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for dev in devices {
        let name = dev
            .description()
            .map(|d| d.name().to_string())
            .ok()
            .filter(|s| !s.trim().is_empty());
        let id = dev
            .id()
            .map(|id| id.to_string())
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| name.clone());
        let (Some(id), Some(name)) = (id, name) else {
            continue;
        };
        out.push(OutputDevice { id, name });
    }
    out
}

/// Normalizes legacy `libmpv` `"wasapi/..."` device IDs and `"auto"`/`""`.
pub(crate) fn normalize_device_id(id: Option<&str>) -> Option<String> {
    let trimmed = id?.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
        return None;
    }
    let stripped = trimmed
        .strip_prefix("wasapi/")
        .or_else(|| trimmed.strip_prefix("WASAPI/"))
        .unwrap_or(trimmed)
        .trim();
    if stripped.is_empty() || stripped.eq_ignore_ascii_case("auto") {
        return None;
    }
    Some(stripped.to_string())
}

fn resolve_cpal_device(requested_id: Option<&str>) -> Option<Device> {
    let host = cpal::default_host();
    let norm = normalize_device_id(requested_id)?;
    if let Ok(parsed) = DeviceId::from_str(&norm)
        && let Some(dev) = host.device_by_id(&parsed)
    {
        return Some(dev);
    }
    let needle = norm.to_ascii_lowercase();
    let tail = needle.strip_prefix("{0.0.0.00000000}.").unwrap_or(&needle);
    if let Ok(devices) = host.output_devices() {
        for dev in devices {
            if let Ok(id) = dev.id() {
                let id_l = id.to_string().to_ascii_lowercase();
                if id_l == needle || id_l.ends_with(tail) {
                    return Some(dev);
                }
            }
            if let Ok(desc) = dev.description()
                && desc.name().to_ascii_lowercase() == needle
            {
                return Some(dev);
            }
        }
    }
    warn!("requested audio output device unavailable ({norm}); falling back to default");
    None
}

/// Converts UI volume slider `0..=1` + `log_volume` flag into physical linear PCM gain `0..=1`.
pub(crate) fn target_volume_gain(slider: f32, log_volume: bool) -> f32 {
    let v = slider.clamp(0.0, 1.0);
    if log_volume { v * v * v } else { v }
}

/// Dynamic RMS loudness follower targeting Normal (-14 dBFS) and Quiet (-18 dBFS).
pub(crate) struct NormFollower {
    mean_sq: f32,
    gain: f32,
    alpha_env: f32,
    alpha_gain: f32,
}

impl NormFollower {
    pub fn new(sample_rate: u32) -> Self {
        let sr = sample_rate.max(8_000) as f32;
        Self {
            mean_sq: 0.04,
            gain: 1.0,
            alpha_env: 1.0 - (-1.0 / (0.35 * sr)).exp(),
            alpha_gain: 1.0 - (-1.0 / (0.60 * sr)).exp(),
        }
    }

    pub fn process(&mut self, l: f32, r: f32, mode: Normalize) -> f32 {
        let target_rms = match mode {
            Normalize::Off => {
                self.gain = 1.0;
                return 1.0;
            }
            Normalize::Normal => 0.200,
            Normalize::Quiet => 0.126,
        };
        let mono_sq = 0.5 * (l * l + r * r);
        self.mean_sq += (mono_sq - self.mean_sq) * self.alpha_env;
        let rms = self.mean_sq.sqrt().max(0.015);
        let desired = (target_rms / rms).clamp(0.25, 2.5);
        self.gain += (desired - self.gain) * self.alpha_gain;
        self.gain
    }

    pub fn current_db(&self, mode: Normalize) -> f32 {
        if mode == Normalize::Off {
            f32::NAN
        } else {
            20.0 * self.gain.log10()
        }
    }
}

/// Gain step per output frame for smooth pause/resume fading or crisp anti-click cut.
pub(crate) fn fade_step_per_frame(sample_rate: u32, fading_in: bool, instant_pause: bool) -> f32 {
    let sr = sample_rate.max(8_000) as f32;
    if instant_pause {
        1.0 / (0.005 * sr)
    } else if fading_in {
        1.0 / (0.140 * sr)
    } else {
        1.0 / (0.180 * sr)
    }
}

/// Asymmetric attack/release envelope for reactive UI background pulse.
pub(crate) fn smooth_level_envelope(prev: f32, target: f32) -> f32 {
    let k = if target > prev { 0.55 } else { 0.18 };
    (prev + (target - prev) * k).clamp(0.0, 1.0)
}

/// Live DSP pipeline ordered strictly:
/// `eq` -> `stereo` -> `reverb` -> `tempo` -> `limiter` (+ `norm`) -> `spectrum`.
pub(crate) struct DspChain {
    eq: Eq,
    stereo: Stereo,
    reverb: Reverb,
    tempo: Tempo,
    limiter: Limiter,
    spectrum: Spectrum,
    norm: NormFollower,
    fade_gain: f32,
    vol_gain: f32,
    level_env: f32,
    sample_rate: u32,
}

impl DspChain {
    pub fn new(status: &AudioStatus, sample_rate: u32) -> Self {
        let init_vol = target_volume_gain(
            f32::from_bits(status.volume.load(Ordering::Relaxed)),
            status.log_volume.load(Ordering::Relaxed),
        );
        Self {
            eq: Eq::new(status.eq.clone(), sample_rate, 2),
            stereo: Stereo::new(status.stereo.clone(), sample_rate),
            reverb: Reverb::new(status.reverb.clone(), sample_rate),
            tempo: Tempo::new(status.speed_arc(), sample_rate),
            limiter: Limiter::new(status.limit.clone(), sample_rate, 2),
            spectrum: Spectrum::new(sample_rate, 2),
            norm: NormFollower::new(sample_rate),
            fade_gain: 0.0,
            vol_gain: init_vol,
            level_env: 0.0,
            sample_rate,
        }
    }

    pub fn reset_temporal(&mut self) {
        self.tempo.reset();
    }

    /// Processes one output stereo frame through `eq -> stereo -> reverb -> tempo -> limiter -> spectrum`.
    pub fn process_frame(
        &mut self,
        status: &AudioStatus,
        norm_mode: Normalize,
        spectrum_on: bool,
        target_vol: f32,
        playing: bool,
        instant_pause: bool,
        upstream_eos: bool,
        mut pull_upstream: impl FnMut() -> Option<[f32; 2]>,
    ) -> ([f32; 2], bool) {
        let fade_in_step = fade_step_per_frame(self.sample_rate, true, instant_pause);
        let fade_out_step = fade_step_per_frame(self.sample_rate, false, instant_pause);
        let vol_alpha = 1.0 - (-1.0 / (0.012 * self.sample_rate as f32)).exp();

        let target_fade = if playing { 1.0 } else { 0.0 };
        let fade_step = if playing { fade_in_step } else { fade_out_step };
        if (self.fade_gain - target_fade).abs() <= fade_step {
            self.fade_gain = target_fade;
        } else if self.fade_gain < target_fade {
            self.fade_gain += fade_step;
        } else {
            self.fade_gain -= fade_step;
        }
        self.vol_gain += (target_vol - self.vol_gain) * vol_alpha;

        if !playing && self.fade_gain <= 0.0005 {
            self.level_env = 0.0;
            if spectrum_on {
                self.spectrum.push(0.0, &status.spectrum);
                self.spectrum.push(0.0, &status.spectrum);
            }
            return ([0.0, 0.0], false);
        }

        // Pull post-EQ / post-Stereo / post-Reverb frame into Tempo stage.
        let mut consumed_upstream = false;
        let eq = &mut self.eq;
        let stereo = &mut self.stereo;
        let reverb = &mut self.reverb;
        let limiter = &mut self.limiter;

        let stretched = self.tempo.next_frame(upstream_eos, || {
            let mut f = pull_upstream()?;
            consumed_upstream = true;
            // 1. Equalizer
            f[0] = eq.process(f[0], 0);
            f[1] = eq.process(f[1], 1);
            // 2. Stereo (crossfeed / mono / balance)
            if stereo.boosts() {
                limiter.boost();
            }
            stereo.process(&mut f);
            // 3. Reverb
            if reverb.process(&mut f) {
                limiter.boost();
            }
            Some(f)
        });

        let Some(mut frame) = stretched else {
            if spectrum_on {
                self.spectrum.push(0.0, &status.spectrum);
                self.spectrum.push(0.0, &status.spectrum);
            }
            return ([0.0, 0.0], false);
        };

        // 5. Normalization + Peak Limiter
        let norm_g = self.norm.process(frame[0], frame[1], norm_mode);
        frame[0] = self.limiter.process(frame[0] * norm_g, 0);
        frame[1] = self.limiter.process(frame[1] * norm_g, 1);

        // 6. Pre-volume post-DSP Spectrum & Level metering
        let meter_g = if target_vol > 1e-4 {
            self.fade_gain
        } else {
            0.0
        };
        let ml = frame[0] * meter_g;
        let mr = frame[1] * meter_g;
        if spectrum_on {
            self.spectrum.push(ml, &status.spectrum);
            self.spectrum.push(mr, &status.spectrum);
        }
        let block_rms = (0.5 * (ml * ml + mr * mr)).sqrt();
        let block_peak = ml.abs().max(mr.abs());
        let level_target = (0.65 * block_rms + 0.35 * block_peak).clamp(0.0, 1.0);
        self.level_env = smooth_level_envelope(self.level_env, level_target);

        let total_g = self.fade_gain * self.vol_gain;
        frame[0] = (frame[0] * total_g).clamp(-1.0, 1.0);
        frame[1] = (frame[1] * total_g).clamp(-1.0, 1.0);
        (frame, true)
    }
}

struct PcmQueue {
    /// Interleaved stereo `[L, R, L, R, ...]` already resampled to `out_rate`.
    samples: VecDeque<f32>,
    out_rate: u32,
    generation: u64,
    track_ms: f64,
    seek_floor_ms: f64,
    eos: bool,
    eos_reported: bool,
    playing: bool,
    started_reported: bool,
    device_id: Option<String>,
    device_dirty: bool,
    reset_dsp_seq: u64,
    shutdown: bool,
}

impl Default for PcmQueue {
    fn default() -> Self {
        Self {
            samples: VecDeque::with_capacity(65_536),
            out_rate: DEFAULT_OUT_RATE,
            generation: 0,
            track_ms: 0.0,
            seek_floor_ms: 0.0,
            eos: false,
            eos_reported: false,
            playing: false,
            started_reported: false,
            device_id: None,
            device_dirty: false,
            reset_dsp_seq: 0,
            shutdown: false,
        }
    }
}

struct SharedState {
    queue: Mutex<PcmQueue>,
    cv: Condvar,
    out_rate: AtomicU32,
    sink_active: AtomicBool,
    alive: AtomicBool,
}

/// Custom `rodio::Source` pulling stereo frames from `PcmQueue` through `DspChain`.
struct DspOutputSource {
    shared: Arc<SharedState>,
    status: Arc<AudioStatus>,
    events: Sender<AudioEvent>,
    wake_ui: Arc<dyn Fn() + Send + Sync>,
    dsp: DspChain,
    pending_r: Option<f32>,
    last_gen_seen: u64,
    last_reset_seq: u64,
    ui_tick: u32,
    sample_rate_nz: std::num::NonZeroU32,
    channels_nz: NonZeroU16,
    closed: Arc<AtomicBool>,
}

impl DspOutputSource {
    fn new(
        shared: Arc<SharedState>,
        status: Arc<AudioStatus>,
        events: Sender<AudioEvent>,
        wake_ui: Arc<dyn Fn() + Send + Sync>,
        sample_rate: u32,
        closed: Arc<AtomicBool>,
    ) -> Self {
        let sr = sample_rate.max(8_000);
        let sample_rate_nz = std::num::NonZeroU32::new(sr).unwrap_or(std::num::NonZeroU32::MIN);
        let channels_nz = NonZeroU16::new(2).unwrap_or(NonZeroU16::MIN);
        let dsp = DspChain::new(&status, sr);
        let last_reset_seq = shared
            .queue
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .reset_dsp_seq;
        Self {
            shared,
            status,
            events,
            wake_ui,
            dsp,
            pending_r: None,
            last_gen_seen: 0,
            last_reset_seq,
            ui_tick: 0,
            sample_rate_nz,
            channels_nz,
            closed,
        }
    }
}

impl Iterator for DspOutputSource {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.closed.load(Ordering::Acquire) {
            return None;
        }
        if let Some(r) = self.pending_r.take() {
            return Some(r);
        }

        let target_vol = target_volume_gain(
            f32::from_bits(self.status.volume.load(Ordering::Relaxed)),
            self.status.log_volume.load(Ordering::Relaxed),
        );
        let norm_mode = match self.status.normalize.load(Ordering::Relaxed) {
            1 => Normalize::Normal,
            2 => Normalize::Quiet,
            _ => Normalize::Off,
        };
        let instant_pause = self.status.instant_pause.load(Ordering::Relaxed);
        let spectrum_on = self.status.spectrum_on.load(Ordering::Relaxed);

        let (frame, notify_started, notify_finished, pos_ms, wake_producer) = {
            let mut q = self.shared.queue.lock().unwrap_or_else(|p| p.into_inner());
            if q.reset_dsp_seq != self.last_reset_seq {
                self.last_reset_seq = q.reset_dsp_seq;
                self.dsp.reset_temporal();
            }
            if q.generation != self.last_gen_seen {
                self.last_gen_seen = q.generation;
                self.dsp.fade_gain = if q.playing { 0.05 } else { 0.0 };
                self.dsp.reset_temporal();
            }
            let playing = q.playing;
            let upstream_eos = q.eos;
            let sr = q.out_rate.max(8_000) as f64;
            let mut popped = false;
            let (out_frame, produced) = self.dsp.process_frame(
                &self.status,
                norm_mode,
                spectrum_on,
                target_vol,
                playing,
                instant_pause,
                upstream_eos,
                || {
                    if q.samples.len() >= 2 {
                        let l = q.samples.pop_front()?;
                        let r = q.samples.pop_front()?;
                        q.track_ms += 1000.0 / sr;
                        popped = true;
                        Some([l, r])
                    } else {
                        None
                    }
                },
            );

            let mut started_evt = None;
            let mut finished_evt = None;
            if produced && !q.started_reported && q.playing && q.generation != 0 {
                q.started_reported = true;
                started_evt = Some(q.generation);
            }
            if q.eos
                && q.samples.len() < 2
                && !produced
                && !q.eos_reported
                && q.playing
                && q.generation != 0
            {
                q.eos_reported = true;
                finished_evt = Some(q.generation);
            }

            let pos = if produced && q.playing {
                Some(q.track_ms.max(q.seek_floor_ms) as u64)
            } else {
                None
            };
            (out_frame, started_evt, finished_evt, pos, popped)
        };

        if wake_producer {
            self.shared.cv.notify_all();
        }
        self.ui_tick = self.ui_tick.wrapping_add(1);
        if self.ui_tick & 255 == 0 {
            self.status
                .level
                .store(self.dsp.level_env.to_bits(), Ordering::Relaxed);
            self.status.norm_db.store(
                self.dsp.norm.current_db(norm_mode).to_bits(),
                Ordering::Relaxed,
            );
            if let Some(ms) = pos_ms {
                self.status.set_position(ms);
            }
        }
        if let Some(gen_id) = notify_started {
            self.status.started_gen.store(gen_id, Ordering::Release);
            self.status.playing.store(true, Ordering::Relaxed);
            let _ = self.events.send(AudioEvent::Started { generation: gen_id });
            (self.wake_ui)();
        }
        if let Some(gen_id) = notify_finished {
            self.status.playing.store(false, Ordering::Relaxed);
            let _ = self
                .events
                .send(AudioEvent::Finished { generation: gen_id });
            (self.wake_ui)();
        }

        self.pending_r = Some(frame[1]);
        Some(frame[0])
    }
}

impl Source for DspOutputSource {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> NonZeroU16 {
        self.channels_nz
    }

    fn sample_rate(&self) -> std::num::NonZeroU32 {
        self.sample_rate_nz
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

fn open_rodio_sink(device_id: Option<&str>) -> Result<MixerDeviceSink> {
    let builder = if let Some(dev) = resolve_cpal_device(device_id) {
        DeviceSinkBuilder::from_device(dev).or_else(|_| DeviceSinkBuilder::from_default_device())?
    } else {
        DeviceSinkBuilder::from_default_device()?
    };
    let sink = builder.open_sink_or_fallback()?;
    Ok(sink)
}

/// Cross-platform `rodio` + `cpal` audio output with lazy idle device closing (~0% idle CPU).
pub(crate) struct RodioOutput {
    shared: Arc<SharedState>,
    thread: Option<thread::JoinHandle<()>>,
}

impl RodioOutput {
    pub fn spawn(
        status: Arc<AudioStatus>,
        events: Sender<AudioEvent>,
        wake_ui: Arc<dyn Fn() + Send + Sync>,
        initial_device: Option<String>,
    ) -> Result<Self> {
        let mut init_q = PcmQueue::default();
        init_q.device_id = normalize_device_id(initial_device.as_deref());
        // Query default device rate upfront without keeping an open stream while idle.
        let init_rate = cpal::default_host()
            .default_output_device()
            .and_then(|d| d.default_output_config().ok())
            .map(|c| c.sample_rate())
            .unwrap_or(DEFAULT_OUT_RATE);
        init_q.out_rate = init_rate.max(8_000);

        let shared = Arc::new(SharedState {
            queue: Mutex::new(init_q),
            cv: Condvar::new(),
            out_rate: AtomicU32::new(init_rate.max(8_000)),
            sink_active: AtomicBool::new(false),
            alive: AtomicBool::new(true),
        });

        let sh_bg = Arc::clone(&shared);
        let handle = thread::Builder::new()
            .name("yourust-rodio-out".to_owned())
            .spawn(move || supervisor_loop(sh_bg, status, events, wake_ui))?;

        Ok(Self {
            shared,
            thread: Some(handle),
        })
    }

    pub fn is_alive(&self) -> bool {
        self.shared.alive.load(Ordering::Relaxed)
    }

    pub fn output_sample_rate(&self) -> u32 {
        self.shared.out_rate.load(Ordering::Relaxed).max(8_000)
    }

    pub fn queued_frames(&self) -> usize {
        self.shared
            .queue
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .samples
            .len()
            / 2
    }

    pub fn reset_stream(&self, generation: u64, start_ms: u64, playing: bool) {
        let mut q = self.shared.queue.lock().unwrap_or_else(|p| p.into_inner());
        q.samples.clear();
        q.generation = generation;
        q.track_ms = start_ms as f64;
        q.seek_floor_ms = start_ms as f64;
        q.eos = false;
        q.eos_reported = false;
        q.playing = playing;
        q.started_reported = false;
        q.reset_dsp_seq = q.reset_dsp_seq.wrapping_add(1);
        self.shared.cv.notify_all();
    }

    pub fn set_playing(&self, playing: bool) {
        let mut q = self.shared.queue.lock().unwrap_or_else(|p| p.into_inner());
        q.playing = playing;
        self.shared.cv.notify_all();
    }

    pub fn stop(&self) {
        let mut q = self.shared.queue.lock().unwrap_or_else(|p| p.into_inner());
        q.samples.clear();
        q.playing = false;
        q.eos = false;
        q.eos_reported = false;
        q.started_reported = false;
        q.reset_dsp_seq = q.reset_dsp_seq.wrapping_add(1);
        self.shared.cv.notify_all();
    }

    pub fn set_device(&self, device_id: Option<String>) {
        let next = normalize_device_id(device_id.as_deref());
        let mut q = self.shared.queue.lock().unwrap_or_else(|p| p.into_inner());
        if q.device_id != next {
            q.device_id = next;
            q.device_dirty = true;
            self.shared.cv.notify_all();
        }
    }

    pub fn mark_eos(&self, generation: u64) {
        let mut q = self.shared.queue.lock().unwrap_or_else(|p| p.into_inner());
        if q.generation == generation {
            q.eos = true;
            self.shared.cv.notify_all();
        }
    }

    /// Pushes interleaved stereo PCM frames already resampled to `output_sample_rate()`.
    pub fn push_stereo(
        &self,
        generation: u64,
        pcm_stereo: &[f32],
        abort: impl Fn() -> bool,
    ) -> bool {
        if pcm_stereo.is_empty() {
            return true;
        }
        let max_frames = self.output_sample_rate() as usize * RING_MAX_FRAMES_SECS;
        let mut q = self.shared.queue.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            if q.shutdown || q.generation != generation || abort() {
                return false;
            }
            if q.samples.len() / 2 < max_frames {
                break;
            }
            let (guard, _) = self
                .shared
                .cv
                .wait_timeout(q, Duration::from_millis(25))
                .unwrap_or_else(|p| p.into_inner());
            q = guard;
        }
        if q.shutdown || q.generation != generation || abort() {
            return false;
        }
        q.samples.extend(pcm_stereo.iter().copied());
        self.shared.cv.notify_all();
        true
    }
}

impl Drop for RodioOutput {
    fn drop(&mut self) {
        {
            let mut q = self.shared.queue.lock().unwrap_or_else(|p| p.into_inner());
            q.shutdown = true;
            q.playing = false;
            q.samples.clear();
            self.shared.cv.notify_all();
        }
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
    }
}

fn supervisor_loop(
    shared: Arc<SharedState>,
    status: Arc<AudioStatus>,
    events: Sender<AudioEvent>,
    wake_ui: Arc<dyn Fn() + Send + Sync>,
) {
    let mut active_sink: Option<(MixerDeviceSink, Arc<AtomicBool>)> = None;
    let mut idle_since: Option<Instant> = None;

    loop {
        let (shutdown, want_open, dev_switch, dev_id) = {
            let mut q = shared.queue.lock().unwrap_or_else(|p| p.into_inner());
            if q.shutdown {
                (true, false, false, None)
            } else {
                let switch = q.device_dirty;
                q.device_dirty = false;
                let need_audio = q.playing;
                (false, need_audio, switch, q.device_id.clone())
            }
        };

        if shutdown {
            if let Some((sink, closed)) = active_sink.take() {
                closed.store(true, Ordering::Release);
                drop(sink);
            }
            break;
        }

        if dev_switch && let Some((sink, closed)) = active_sink.take() {
            closed.store(true, Ordering::Release);
            drop(sink);
            shared.sink_active.store(false, Ordering::Release);
            debug!("rodio: closed old sink for device switch");
        }

        if want_open {
            idle_since = None;
            if active_sink.is_none() {
                match open_rodio_sink(dev_id.as_deref()) {
                    Ok(mut sink) => {
                        sink.log_on_drop(false);
                        let sr = sink.config().sample_rate().get().max(8_000);
                        shared.out_rate.store(sr, Ordering::Relaxed);
                        {
                            let mut q = shared.queue.lock().unwrap_or_else(|p| p.into_inner());
                            q.out_rate = sr;
                        }
                        let closed = Arc::new(AtomicBool::new(false));
                        let src = DspOutputSource::new(
                            Arc::clone(&shared),
                            Arc::clone(&status),
                            events.clone(),
                            Arc::clone(&wake_ui),
                            sr,
                            Arc::clone(&closed),
                        );
                        sink.mixer().add(src);
                        active_sink = Some((sink, closed));
                        shared.sink_active.store(true, Ordering::Release);
                        info!("rodio audio sink opened at {sr} Hz");
                    }
                    Err(err) => {
                        warn!("failed to open rodio output sink: {err}");
                        thread::sleep(Duration::from_millis(250));
                        continue;
                    }
                }
            }
        } else if active_sink.is_some() {
            let since = *idle_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= IDLE_CLOSE_AFTER {
                if let Some((sink, closed)) = active_sink.take() {
                    closed.store(true, Ordering::Release);
                    drop(sink);
                }
                shared.sink_active.store(false, Ordering::Release);
                status.level.store(0.0f32.to_bits(), Ordering::Relaxed);
                for bar in &status.spectrum {
                    bar.store(0, Ordering::Relaxed);
                }
                debug!("rodio audio sink closed while idle (~0% CPU)");
            }
        }

        let wait = if active_sink.is_some() {
            Duration::from_millis(100)
        } else {
            Duration::from_millis(250)
        };
        let q = shared.queue.lock().unwrap_or_else(|p| p.into_inner());
        if !q.shutdown && !q.device_dirty && (active_sink.is_some() || !q.playing) {
            let _ = shared.cv.wait_timeout(q, wait);
        }
    }

    shared.alive.store(false, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::reverb::RoomSize;
    use crate::audio::stereo::{Crossfeed, Settings as StereoSettings};

    #[test]
    fn volume_gain_curve_is_continuous() {
        assert!((target_volume_gain(0.5, true) - 0.125).abs() < 1e-6);
        assert!((target_volume_gain(0.5, false) - 0.5).abs() < 1e-6);
        let slider_log = 0.5f32;
        assert!(
            (target_volume_gain(slider_log, true) - target_volume_gain(slider_log.powi(3), false))
                .abs()
                < 1e-6
        );
    }

    #[test]
    fn normalizes_legacy_wasapi_prefix() {
        assert_eq!(normalize_device_id(None), None);
        assert_eq!(normalize_device_id(Some("auto")), None);
        assert_eq!(normalize_device_id(Some("wasapi/")), None);
        assert_eq!(
            normalize_device_id(Some("wasapi/{abc-123}")),
            Some("{abc-123}".to_string())
        );
    }

    #[test]
    fn full_dsp_chain_processes_eq_stereo_reverb_tempo_limiter_and_spectrum() {
        let status = AudioStatus::default();
        status.volume.store(1.0f32.to_bits(), Ordering::Relaxed);
        status
            .normalize
            .store(Normalize::Normal as u8, Ordering::Relaxed);
        status.limit.store(true, Ordering::Relaxed);
        status.spectrum_on.store(true, Ordering::Relaxed);
        status.eq.set(
            true,
            &[4.0, 3.0, 2.0, 0.0, 0.0, 1.0, 2.0, 0.0, 0.0, 0.0],
            true,
        );
        status.stereo.set(StereoSettings {
            crossfeed: Crossfeed::Light,
            mono: false,
            balance: 10,
        });
        status.reverb.set(25, RoomSize::Room);
        status.speed.set(1.25);
        status.speed.set_keep_pitch(true);

        let sr = 48_000u32;
        let mut chain = DspChain::new(&status, sr);
        let mut idx = 0usize;
        let mut max_abs = 0.0f32;

        for _ in 0..12_000 {
            let (out, produced) = chain.process_frame(
                &status,
                Normalize::Normal,
                true,
                1.0,
                true,
                false,
                false,
                || {
                    let s =
                        (2.0 * std::f32::consts::PI * 1_000.0 * idx as f32 / sr as f32).sin() * 0.9;
                    idx += 1;
                    Some([s, s])
                },
            );
            assert!(produced);
            assert!(out[0].is_finite() && out[1].is_finite());
            max_abs = max_abs.max(out[0].abs()).max(out[1].abs());
        }

        assert!(
            max_abs <= 0.92,
            "limiter ceiling should hold peaks near -1 dBFS, got {max_abs}"
        );
        let bars = status.spectrum();
        assert!(
            bars.iter().any(|&b| b > 0.05),
            "expected non-zero spectrum bar energy for 1 kHz tone: {bars:?}"
        );
    }

    #[test]
    fn list_output_devices_succeeds_without_panicking() {
        for d in list_output_devices() {
            assert!(!d.id.is_empty());
            assert!(!d.name.is_empty());
        }
    }

    #[test]
    fn fade_step_and_level_envelope_math_is_consistent() {
        let sr = 48_000;
        let instant = fade_step_per_frame(sr, false, true);
        let smooth_in = fade_step_per_frame(sr, true, false);
        let smooth_out = fade_step_per_frame(sr, false, false);
        assert!(instant > smooth_in && smooth_in > smooth_out);
        assert!((smooth_level_envelope(0.0, 1.0) - 0.55).abs() < 1e-6);
        assert!((smooth_level_envelope(1.0, 0.0) - 0.82).abs() < 1e-6);
    }
}
