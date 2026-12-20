//! Native Windows WASAPI shared-mode event-driven audio output with live Rust DSP.

use std::collections::VecDeque;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use log::{debug, info, warn};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, HANDLE, RPC_E_CHANGED_MODE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    AUDCLNT_E_DEVICE_INVALIDATED, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
    DEVICE_STATE_ACTIVE, IAudioClient, IAudioRenderClient, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, WAVEFORMATEX, eConsole, eRender,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantClear;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize, STGM_READ,
};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObject};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::core::{GUID, HSTRING, PCWSTR};

use super::eq::Eq;
use super::limiter::Limiter;
use super::reverb::Reverb;
use super::spectrum::Spectrum;
use super::stereo::Stereo;
use super::{AudioEvent, AudioStatus, Normalize, OutputDevice};
use crossbeam_channel::Sender;

const WAVE_FORMAT_IEEE_FLOAT_TAG: u16 = 0x0003;
const TARGET_OUT_RATE: u32 = 48_000;
const TARGET_CHANNELS: u16 = 2;
/// ~4 seconds of 48 kHz stereo f32 PCM max queued in the ring (~1.5 MB peak).
const RING_MAX_FRAMES: usize = 48_000 * 4;
const HNS_BUFFER_DURATION: i64 = 400_000; // 40 ms in 100-ns units

struct ComGuard {
    initialized: bool,
}

impl ComGuard {
    fn enter() -> Result<Self> {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_ok() {
            Ok(Self { initialized: true })
        } else if hr == RPC_E_CHANGED_MODE {
            Ok(Self { initialized: false })
        } else {
            hr.ok().context("CoInitializeEx failed")?;
            Ok(Self { initialized: true })
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.initialized {
            unsafe { CoUninitialize() };
        }
    }
}

struct OwnedHandle(HANDLE);
unsafe impl Send for OwnedHandle {}
unsafe impl Sync for OwnedHandle {}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// Normalizes legacy `libmpv` `"wasapi/..."` device IDs and `"auto"`/`""` to raw WASAPI endpoint IDs.
pub(crate) fn normalize_wasapi_device_id(id: Option<&str>) -> Option<String> {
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
    // A bare endpoint GUID needs the MMDevice prefix that `GetDevice` expects.
    if stripped.starts_with('{') && stripped.ends_with('}') && !stripped.contains(".{") {
        return Some(format!("{{0.0.0.00000000}}.{stripped}"));
    }
    Some(stripped.to_string())
}

/// Finds an active render endpoint by full id, id tail, or friendly name.
fn find_endpoint_by_tail(enumerator: &IMMDeviceEnumerator, norm_id: &str) -> Option<IMMDevice> {
    let tail = norm_id
        .strip_prefix("{0.0.0.00000000}.")
        .unwrap_or(norm_id)
        .to_ascii_lowercase();
    let full = norm_id.to_ascii_lowercase();
    let collection = unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) }.ok()?;
    let count = unsafe { collection.GetCount() }.unwrap_or(0);
    for idx in 0..count {
        let Ok(dev) = (unsafe { collection.Item(idx) }) else {
            continue;
        };
        let Ok(id_pwstr) = (unsafe { dev.GetId() }) else {
            continue;
        };
        let id = unsafe { id_pwstr.to_string() }
            .unwrap_or_default()
            .to_ascii_lowercase();
        unsafe { CoTaskMemFree(Some(id_pwstr.0.cast())) };
        if id == full || id.ends_with(&tail) {
            return Some(dev);
        }
        if read_device_friendly_name(&dev).is_some_and(|n| n.to_ascii_lowercase() == tail) {
            return Some(dev);
        }
    }
    None
}

/// Enumerates active Windows audio render endpoints via WASAPI `IMMDeviceEnumerator`.
pub(crate) fn list_wasapi_devices() -> Vec<OutputDevice> {
    let Ok(_com) = ComGuard::enter() else {
        return Vec::new();
    };
    let Ok(enumerator): Result<IMMDeviceEnumerator, _> =
        (unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) })
    else {
        return Vec::new();
    };
    let Ok(collection) = (unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) })
    else {
        return Vec::new();
    };
    let count = unsafe { collection.GetCount() }.unwrap_or(0);
    let mut devices = Vec::with_capacity(count as usize);

    for idx in 0..count {
        let Ok(dev) = (unsafe { collection.Item(idx) }) else {
            continue;
        };
        let Ok(id_pwstr) = (unsafe { dev.GetId() }) else {
            continue;
        };
        let id = unsafe { id_pwstr.to_string() }.unwrap_or_default();
        unsafe { CoTaskMemFree(Some(id_pwstr.0.cast())) };
        if id.is_empty() {
            continue;
        }
        let name = read_device_friendly_name(&dev).unwrap_or_else(|| id.clone());
        devices.push(OutputDevice { id, name });
    }
    devices
}

fn read_device_friendly_name(dev: &IMMDevice) -> Option<String> {
    let store: IPropertyStore = unsafe { dev.OpenPropertyStore(STGM_READ) }.ok()?;
    let mut prop = unsafe { store.GetValue(&PKEY_Device_FriendlyName) }.ok()?;
    let name = prop.to_string();
    unsafe {
        let _ = PropVariantClear(&mut prop);
    }
    let trimmed = name.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Converts UI volume slider `0..=1` + `log_volume` flag into physical linear PCM gain `0..=1`.
pub(crate) fn target_volume_gain(slider: f32, log_volume: bool) -> f32 {
    let v = slider.clamp(0.0, 1.0);
    if log_volume { v * v * v } else { v }
}

struct PcmQueue {
    /// Interleaved stereo `[L, R, L, R, ...]` samples in `src_rate`.
    samples: VecDeque<f32>,
    src_rate: u32,
    generation: u64,
    track_ms: f64,
    seek_floor_ms: f64,
    eos: bool,
    eos_reported: bool,
    playing: bool,
    ended_at: bool,
    phase: f64,
    started_reported: bool,
    device_id: Option<String>,
    device_dirty: bool,
    shutdown: bool,
}

impl Default for PcmQueue {
    fn default() -> Self {
        Self {
            samples: VecDeque::with_capacity(65_536),
            src_rate: 44_100,
            generation: 0,
            track_ms: 0.0,
            seek_floor_ms: 0.0,
            eos: false,
            eos_reported: false,
            playing: false,
            ended_at: false,
            phase: 0.0,
            started_reported: false,
            device_id: None,
            device_dirty: false,
            shutdown: false,
        }
    }
}

/// Handle to push decoded stereo/mono PCM frames to the WASAPI render thread.
pub(crate) struct WasapiOutput {
    state: Arc<(Mutex<PcmQueue>, Condvar)>,
    wake_event: Arc<OwnedHandle>,
    thread: Option<thread::JoinHandle<()>>,
    alive: Arc<AtomicBool>,
}

impl WasapiOutput {
    pub fn spawn(
        status: Arc<AudioStatus>,
        events: Sender<AudioEvent>,
        wake_ui: Arc<dyn Fn() + Send + Sync>,
        initial_device: Option<String>,
    ) -> Result<Self> {
        let raw_event = unsafe { CreateEventW(None, false, false, None) }
            .context("CreateEventW for WASAPI failed")?;
        let wake_event = Arc::new(OwnedHandle(raw_event));

        let mut init_q = PcmQueue::default();
        init_q.device_id = initial_device.filter(|s| !s.is_empty());
        let state = Arc::new((Mutex::new(init_q), Condvar::new()));
        let alive = Arc::new(AtomicBool::new(true));

        let (ready_tx, ready_rx) = crossbeam_channel::bounded::<Result<()>>(1);
        let state_bg = Arc::clone(&state);
        let wake_ev_bg = Arc::clone(&wake_event);
        let alive_bg = Arc::clone(&alive);

        let handle = thread::Builder::new()
            .name("yourust-wasapi".to_owned())
            .spawn(move || {
                render_loop(
                    state_bg, wake_ev_bg, status, events, wake_ui, ready_tx, alive_bg,
                );
            })
            .context("failed to spawn WASAPI render thread")?;

        match ready_rx.recv_timeout(Duration::from_secs(3)) {
            Ok(Ok(())) => Ok(Self {
                state,
                wake_event,
                thread: Some(handle),
                alive,
            }),
            Ok(Err(err)) => {
                alive.store(false, Ordering::Relaxed);
                let _ = handle.join();
                Err(err)
            }
            Err(_) => {
                alive.store(false, Ordering::Relaxed);
                Err(anyhow!("WASAPI render thread timed out during init"))
            }
        }
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Relaxed)
    }

    /// Stereo frames currently queued for the render thread.
    pub fn queued_frames(&self) -> usize {
        let (lock, _) = &*self.state;
        let q = lock.lock().unwrap_or_else(|p| p.into_inner());
        q.samples.len() / 2
    }

    /// Resets the queue for a new track or seek offset (`generation`, `start_ms`, `src_rate`).
    pub fn reset_stream(&self, generation: u64, start_ms: u64, src_rate: u32, playing: bool) {
        let (lock, cv) = &*self.state;
        let mut q = lock.lock().unwrap_or_else(|p| p.into_inner());
        q.samples.clear();
        q.src_rate = src_rate.max(8_000);
        q.generation = generation;
        q.track_ms = start_ms as f64;
        q.seek_floor_ms = start_ms as f64;
        q.phase = 0.0;
        q.eos = false;
        q.eos_reported = false;
        q.ended_at = false;
        q.playing = playing;
        q.started_reported = false;
        cv.notify_all();
        unsafe {
            let _ = SetEvent(self.wake_event.0);
        }
    }

    /// Updates paused/playing state for the current generation.
    pub fn set_playing(&self, playing: bool) {
        let (lock, cv) = &*self.state;
        let mut q = lock.lock().unwrap_or_else(|p| p.into_inner());
        q.playing = playing;
        cv.notify_all();
        unsafe {
            let _ = SetEvent(self.wake_event.0);
        }
    }

    /// Stops output and drains buffers cleanly.
    pub fn stop(&self) {
        let (lock, cv) = &*self.state;
        let mut q = lock.lock().unwrap_or_else(|p| p.into_inner());
        q.samples.clear();
        q.playing = false;
        q.eos = false;
        q.eos_reported = false;
        q.phase = 0.0;
        q.started_reported = false;
        cv.notify_all();
        unsafe {
            let _ = SetEvent(self.wake_event.0);
        }
    }

    pub fn set_device(&self, device_id: Option<String>) {
        let (lock, cv) = &*self.state;
        let mut q = lock.lock().unwrap_or_else(|p| p.into_inner());
        let next = device_id.filter(|s| !s.is_empty());
        if q.device_id != next {
            q.device_id = next;
            q.device_dirty = true;
            cv.notify_all();
            unsafe {
                let _ = SetEvent(self.wake_event.0);
            }
        }
    }

    pub fn mark_eos(&self, generation: u64) {
        let (lock, cv) = &*self.state;
        let mut q = lock.lock().unwrap_or_else(|p| p.into_inner());
        if q.generation == generation {
            q.eos = true;
            cv.notify_all();
            unsafe {
                let _ = SetEvent(self.wake_event.0);
            }
        }
    }

    /// Pushes interleaved PCM samples (`channels` 1 or 2) into the ring, blocking briefly on backpressure
    /// unless `abort()` returns `true` or `generation` changes.
    pub fn push_pcm(
        &self,
        generation: u64,
        src_rate: u32,
        channels: u16,
        pcm: &[f32],
        abort: impl Fn() -> bool,
    ) -> bool {
        if pcm.is_empty() {
            return true;
        }
        let ch = channels.max(1) as usize;
        let (lock, cv) = &*self.state;
        let mut q = lock.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            if q.shutdown || q.generation != generation || abort() {
                return false;
            }
            if q.samples.len() / 2 < RING_MAX_FRAMES {
                break;
            }
            let (guard, _) = cv
                .wait_timeout(q, Duration::from_millis(20))
                .unwrap_or_else(|p| p.into_inner());
            q = guard;
        }
        if q.generation != generation || q.shutdown || abort() {
            return false;
        }
        q.src_rate = src_rate.max(8_000);
        match ch {
            1 => {
                q.samples.reserve(pcm.len() * 2);
                for &s in pcm {
                    q.samples.push_back(s);
                    q.samples.push_back(s);
                }
            }
            2 => q.samples.extend(pcm.iter().copied()),
            n => {
                for frame in pcm.chunks_exact(n) {
                    q.samples.push_back(frame[0]);
                    q.samples.push_back(frame[1]);
                }
            }
        }
        cv.notify_all();
        true
    }
}

impl Drop for WasapiOutput {
    fn drop(&mut self) {
        {
            let (lock, cv) = &*self.state;
            let mut q = lock.lock().unwrap_or_else(|p| p.into_inner());
            q.shutdown = true;
            q.playing = false;
            q.samples.clear();
            cv.notify_all();
        }
        unsafe {
            let _ = SetEvent(self.wake_event.0);
        }
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
    }
}

struct OpenedEndpoint {
    client: IAudioClient,
    render: IAudioRenderClient,
    sample_rate: u32,
    channels: u16,
    buffer_frames: u32,
}

impl OpenedEndpoint {
    fn open(device_id: Option<&str>, event: HANDLE) -> Result<Self> {
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
                .context("CoCreateInstance(MMDeviceEnumerator)")?;
        let device = if let Some(id) = normalize_wasapi_device_id(device_id) {
            let wide = HSTRING::from(id.as_str());
            match unsafe { enumerator.GetDevice(PCWSTR(wide.as_ptr())) } {
                Ok(dev) => dev,
                Err(err) => match find_endpoint_by_tail(&enumerator, &id) {
                    Some(dev) => dev,
                    None => {
                        warn!(
                            "requested audio device unavailable ({err}); falling back to default"
                        );
                        unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
                            .context("GetDefaultAudioEndpoint")?
                    }
                },
            }
        } else {
            unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
                .context("GetDefaultAudioEndpoint")?
        };

        let client: IAudioClient =
            unsafe { device.Activate(CLSCTX_ALL, None) }.context("IMMDevice::Activate")?;

        let mix_ptr = unsafe { client.GetMixFormat() }.context("GetMixFormat")?;
        let mix_rate = unsafe { (*mix_ptr).nSamplesPerSec };
        unsafe { CoTaskMemFree(Some(mix_ptr.cast())) };

        // Prefer 48 kHz stereo float32 with OS SRC; fallback to device mix rate if rejected.
        let mut chosen_rate = TARGET_OUT_RATE;
        if try_initialize_shared(&client, TARGET_OUT_RATE, TARGET_CHANNELS).is_err() {
            let fallback_rate = mix_rate.max(8_000);
            try_initialize_shared(&client, fallback_rate, TARGET_CHANNELS)
                .context("IAudioClient::Initialize failed")?;
            chosen_rate = fallback_rate;
        }

        unsafe { client.SetEventHandle(event) }.context("IAudioClient::SetEventHandle")?;
        let buffer_frames = unsafe { client.GetBufferSize() }.context("GetBufferSize")?;
        let render: IAudioRenderClient =
            unsafe { client.GetService() }.context("IAudioClient::GetService")?;

        debug!(
            "WASAPI endpoint opened: rate={chosen_rate} Hz, ch={TARGET_CHANNELS}, buf={buffer_frames} frames"
        );
        Ok(Self {
            client,
            render,
            sample_rate: chosen_rate,
            channels: TARGET_CHANNELS,
            buffer_frames,
        })
    }
}

fn try_initialize_shared(client: &IAudioClient, rate: u32, channels: u16) -> Result<()> {
    let block_align = channels * 4;
    let fmt = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_IEEE_FLOAT_TAG,
        nChannels: channels,
        nSamplesPerSec: rate,
        nAvgBytesPerSec: rate * u32::from(block_align),
        nBlockAlign: block_align,
        wBitsPerSample: 32,
        cbSize: 0,
    };
    let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
        | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
        | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            flags,
            HNS_BUFFER_DURATION,
            0,
            &fmt,
            Some(ptr::null::<GUID>()),
        )
    }
    .context("IAudioClient::Initialize")
}

/// Dynamic RMS loudness follower matching Spotify/mpv Normal (-14 dBFS) and Quiet (-18 dBFS) targets.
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
            Normalize::Normal => 0.200, // ~-14 dBFS
            Normalize::Quiet => 0.126,  // ~-18 dBFS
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

struct DspChain {
    eq: Eq,
    stereo: Stereo,
    reverb: Reverb,
    limiter: Limiter,
    spectrum: Spectrum,
    norm: NormFollower,
    fade_gain: f32,
    vol_gain: f32,
    level_env: f32,
    sample_rate: u32,
}

impl DspChain {
    fn new(status: &AudioStatus, sample_rate: u32, channels: u16) -> Self {
        let init_vol = target_volume_gain(
            f32::from_bits(status.volume.load(Ordering::Relaxed)),
            status.log_volume.load(Ordering::Relaxed),
        );
        Self {
            eq: Eq::new(status.eq.clone(), sample_rate, channels),
            stereo: Stereo::new(status.stereo.clone(), sample_rate),
            reverb: Reverb::new(status.reverb.clone(), sample_rate),
            limiter: Limiter::new(status.limit.clone(), sample_rate, channels),
            spectrum: Spectrum::new(sample_rate, channels),
            norm: NormFollower::new(sample_rate),
            fade_gain: 0.0,
            vol_gain: init_vol,
            level_env: 0.0,
            sample_rate,
        }
    }
}

/// Linearly interpolates a stereo sample pair `(l, r)` at fractional `phase` inside `samples`.
#[inline]
pub(crate) fn interpolate_stereo(samples: &VecDeque<f32>, phase: f64) -> [f32; 2] {
    let frames = samples.len() / 2;
    if frames == 0 {
        return [0.0, 0.0];
    }
    let idx = (phase as usize).min(frames - 1);
    let next = (idx + 1).min(frames - 1);
    let frac = (phase - idx as f64).clamp(0.0, 1.0) as f32;
    let base0 = idx * 2;
    let base1 = next * 2;
    let l0 = samples[base0];
    let r0 = samples[base0 + 1];
    let l1 = samples[base1];
    let r1 = samples[base1 + 1];
    [l0 + (l1 - l0) * frac, r0 + (r1 - r0) * frac]
}

fn render_loop(
    state: Arc<(Mutex<PcmQueue>, Condvar)>,
    wake_event: Arc<OwnedHandle>,
    status: Arc<AudioStatus>,
    events: Sender<AudioEvent>,
    wake_ui: Arc<dyn Fn() + Send + Sync>,
    ready_tx: Sender<Result<()>>,
    alive: Arc<AtomicBool>,
) {
    let Ok(_com) = ComGuard::enter() else {
        let _ = ready_tx.send(Err(anyhow!("WASAPI COM initialization failed")));
        alive.store(false, Ordering::Relaxed);
        return;
    };

    let initial_dev = {
        let (lock, _) = &*state;
        lock.lock()
            .unwrap_or_else(|p| p.into_inner())
            .device_id
            .clone()
    };

    let mut endpoint = match OpenedEndpoint::open(initial_dev.as_deref(), wake_event.0) {
        Ok(ep) => {
            let _ = ready_tx.send(Ok(()));
            ep
        }
        Err(err) => {
            let _ = ready_tx.send(Err(err));
            alive.store(false, Ordering::Relaxed);
            return;
        }
    };

    let mut dsp = DspChain::new(&status, endpoint.sample_rate, endpoint.channels);
    let mut started_client = false;
    let mut last_gen_seen = 0u64;
    let mut ui_level_tick = 0u32;

    loop {
        let (should_stop, dev_switch, sleep_idle) = {
            let (lock, _) = &*state;
            let mut q = lock.lock().unwrap_or_else(|p| p.into_inner());
            if q.shutdown {
                (true, None, false)
            } else {
                let switch = q.device_dirty.then(|| {
                    q.device_dirty = false;
                    q.device_id.clone()
                });
                let idle = !q.playing && (dsp.fade_gain <= 0.0005 || q.samples.len() < 2);
                (false, switch, idle)
            }
        };

        if should_stop {
            if started_client {
                unsafe {
                    let _ = endpoint.client.Stop();
                }
            }
            break;
        }

        if let Some(new_dev) = dev_switch {
            if started_client {
                unsafe {
                    let _ = endpoint.client.Stop();
                }
                started_client = false;
            }
            match OpenedEndpoint::open(new_dev.as_deref(), wake_event.0) {
                Ok(ep) => {
                    info!("WASAPI switched output endpoint");
                    if ep.sample_rate != dsp.sample_rate {
                        dsp = DspChain::new(&status, ep.sample_rate, ep.channels);
                    }
                    endpoint = ep;
                }
                Err(err) => {
                    warn!("WASAPI device switch failed: {err}");
                }
            }
        }

        if sleep_idle {
            if started_client {
                unsafe {
                    let _ = endpoint.client.Stop();
                    let _ = endpoint.client.Reset();
                }
                started_client = false;
            }
            dsp.level_env = 0.0;
            status.level.store(0.0f32.to_bits(), Ordering::Relaxed);
            for bar in &status.spectrum {
                bar.store(0, Ordering::Relaxed);
            }
            let (lock, cv) = &*state;
            let q = lock.lock().unwrap_or_else(|p| p.into_inner());
            if !q.shutdown && !q.playing && !q.device_dirty {
                let _ = cv.wait_timeout(q, Duration::from_millis(250));
            }
            continue;
        }

        if !started_client {
            if unsafe { endpoint.client.Start() }.is_err() {
                thread::sleep(Duration::from_millis(50));
                continue;
            }
            started_client = true;
        }

        let wait_res = unsafe { WaitForSingleObject(wake_event.0, 40) };
        if wait_res != WAIT_OBJECT_0 {
            continue;
        }

        let padding = match unsafe { endpoint.client.GetCurrentPadding() } {
            Ok(p) => p,
            Err(err) if err.code() == AUDCLNT_E_DEVICE_INVALIDATED => {
                warn!("WASAPI endpoint invalidated; reopening default device");
                started_client = false;
                let dev_id = {
                    let (lock, _) = &*state;
                    lock.lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .device_id
                        .clone()
                };
                thread::sleep(Duration::from_millis(100));
                if let Ok(ep) = OpenedEndpoint::open(dev_id.as_deref(), wake_event.0) {
                    if ep.sample_rate != dsp.sample_rate {
                        dsp = DspChain::new(&status, ep.sample_rate, ep.channels);
                    }
                    endpoint = ep;
                }
                continue;
            }
            Err(_) => continue,
        };

        let avail = endpoint.buffer_frames.saturating_sub(padding);
        if avail == 0 {
            continue;
        }

        let Ok(buf_ptr) = (unsafe { endpoint.render.GetBuffer(avail) }) else {
            continue;
        };
        let out_slice =
            unsafe { std::slice::from_raw_parts_mut(buf_ptr.cast::<f32>(), avail as usize * 2) };

        let target_vol = target_volume_gain(
            f32::from_bits(status.volume.load(Ordering::Relaxed)),
            status.log_volume.load(Ordering::Relaxed),
        );
        let speed = f64::from(status.speed().clamp(0.25, 4.0));
        let norm_mode = match status.normalize.load(Ordering::Relaxed) {
            1 => Normalize::Normal,
            2 => Normalize::Quiet,
            _ => Normalize::Off,
        };
        let instant_pause = status.instant_pause.load(Ordering::Relaxed);
        let spectrum_on = status.spectrum_on.load(Ordering::Relaxed);
        let fade_in_step = fade_step_per_frame(dsp.sample_rate, true, instant_pause);
        let fade_out_step = fade_step_per_frame(dsp.sample_rate, false, instant_pause);
        let vol_alpha = 1.0 - (-1.0 / (0.012 * dsp.sample_rate as f32)).exp();

        let (notify_started, notify_finished, new_track_ms) = {
            let (lock, cv) = &*state;
            let mut q = lock.lock().unwrap_or_else(|p| p.into_inner());
            if q.generation != last_gen_seen {
                last_gen_seen = q.generation;
                dsp.fade_gain = if q.playing { 0.05 } else { 0.0 };
            }

            let step_src = (f64::from(q.src_rate) * speed) / f64::from(dsp.sample_rate);
            let mut started_evt = None;
            let mut finished_evt = None;
            let mut peak_abs = 0.0f32;
            let mut sum_sq = 0.0f32;
            let mut meter_frames = 0u32;
            let mut consumed_any = false;

            for frame in out_slice.chunks_exact_mut(2) {
                let target_fade = if q.playing { 1.0 } else { 0.0 };
                let fade_step = if q.playing {
                    fade_in_step
                } else {
                    fade_out_step
                };
                if (dsp.fade_gain - target_fade).abs() <= fade_step {
                    dsp.fade_gain = target_fade;
                } else if dsp.fade_gain < target_fade {
                    dsp.fade_gain += fade_step;
                } else {
                    dsp.fade_gain -= fade_step;
                }
                dsp.vol_gain += (target_vol - dsp.vol_gain) * vol_alpha;

                let has_audio = q.samples.len() >= 2 && (q.playing || dsp.fade_gain > 0.0005);
                let mut stereo_frame = if has_audio {
                    consumed_any = true;
                    let s = interpolate_stereo(&q.samples, q.phase);
                    // Keep advancing through queued audio during pause fade-out so playback decays smoothly.
                    q.phase += step_src;
                    let advance = q.phase as usize;
                    if advance > 0 {
                        let avail_frames = q.samples.len() / 2;
                        let drain_frames = advance.min(avail_frames.saturating_sub(1).max(1));
                        let drop_count = (drain_frames * 2).min(q.samples.len());
                        q.samples.drain(..drop_count);
                        q.phase -= drain_frames as f64;
                        q.track_ms += (drain_frames as f64 * 1000.0) / f64::from(q.src_rate);
                    }
                    s
                } else {
                    [0.0, 0.0]
                };

                // Run Rust DSP chain on output rate
                if dsp.fade_gain > 0.0 {
                    stereo_frame[0] = dsp.eq.process(stereo_frame[0], 0);
                    stereo_frame[1] = dsp.eq.process(stereo_frame[1], 1);
                    if dsp.stereo.boosts() {
                        dsp.limiter.boost();
                    }
                    dsp.stereo.process(&mut stereo_frame);
                    let _ = dsp.reverb.process(&mut stereo_frame);
                    let norm_g = dsp
                        .norm
                        .process(stereo_frame[0], stereo_frame[1], norm_mode);
                    stereo_frame[0] = dsp.limiter.process(stereo_frame[0] * norm_g, 0);
                    stereo_frame[1] = dsp.limiter.process(stereo_frame[1] * norm_g, 1);

                    // Pre-volume post-DSP metering keeps Visualizer & Pulse vivid even at low volume.
                    let meter_g = if target_vol > 1e-4 {
                        dsp.fade_gain
                    } else {
                        0.0
                    };
                    let ml = stereo_frame[0] * meter_g;
                    let mr = stereo_frame[1] * meter_g;
                    peak_abs = peak_abs.max(ml.abs()).max(mr.abs());
                    sum_sq += 0.5 * (ml * ml + mr * mr);
                    meter_frames += 1;
                    if spectrum_on {
                        dsp.spectrum.push(ml, &status.spectrum);
                        dsp.spectrum.push(mr, &status.spectrum);
                    }

                    let total_g = dsp.fade_gain * dsp.vol_gain;
                    stereo_frame[0] *= total_g;
                    stereo_frame[1] *= total_g;
                } else if spectrum_on {
                    dsp.spectrum.push(0.0, &status.spectrum);
                    dsp.spectrum.push(0.0, &status.spectrum);
                }

                frame[0] = stereo_frame[0].clamp(-1.0, 1.0);
                frame[1] = stereo_frame[1].clamp(-1.0, 1.0);
            }

            if consumed_any && !q.started_reported && q.playing {
                q.started_reported = true;
                started_evt = Some(q.generation);
            }
            if q.eos && q.samples.len() < 2 && !q.eos_reported && q.playing && q.generation != 0 {
                q.eos_reported = true;
                finished_evt = Some(q.generation);
            }
            if consumed_any {
                cv.notify_all();
            }

            let rms = if meter_frames > 0 {
                (sum_sq / meter_frames as f32).sqrt()
            } else {
                0.0
            };
            let block_level = (0.65 * rms + 0.35 * peak_abs).clamp(0.0, 1.0);
            dsp.level_env = smooth_level_envelope(dsp.level_env, block_level);
            status
                .level
                .store(dsp.level_env.to_bits(), Ordering::Relaxed);

            ui_level_tick = ui_level_tick.wrapping_add(1);
            if ui_level_tick & 3 == 0 {
                status
                    .norm_db
                    .store(dsp.norm.current_db(norm_mode).to_bits(), Ordering::Relaxed);
            }

            let hw_latency_ms = (f64::from(padding) * 1000.0 / f64::from(dsp.sample_rate)) * speed;
            let pos_ms = if consumed_any && q.playing {
                Some((q.track_ms - hw_latency_ms).max(q.seek_floor_ms) as u64)
            } else {
                None
            };
            (started_evt, finished_evt, pos_ms)
        };

        unsafe {
            let _ = endpoint.render.ReleaseBuffer(avail, 0);
        }

        if let Some(ms) = new_track_ms {
            status.set_position(ms);
        }
        if let Some(gen_id) = notify_started {
            status.started_gen.store(gen_id, Ordering::Release);
            status.playing.store(true, Ordering::Relaxed);
            let _ = events.send(AudioEvent::Started { generation: gen_id });
            wake_ui();
        }
        if let Some(gen_id) = notify_finished {
            status.playing.store(false, Ordering::Relaxed);
            let _ = events.send(AudioEvent::Finished { generation: gen_id });
            wake_ui();
        }
    }

    alive.store(false, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_gain_curve_is_continuous_with_mpv_cubic_model() {
        assert!((target_volume_gain(0.5, true) - 0.125).abs() < 1e-6);
        assert!((target_volume_gain(0.5, false) - 0.5).abs() < 1e-6);
        // Log <-> linear conversion formula from AudioHandle::set_log_volume preserves gain
        let slider_log = 0.5f32;
        let slider_lin = slider_log.powi(3);
        assert!(
            (target_volume_gain(slider_log, true) - target_volume_gain(slider_lin, false)).abs()
                < 1e-6
        );
    }

    #[test]
    fn interpolate_stereo_resamples_smoothly() {
        let q = VecDeque::from(vec![0.0f32, 1.0, 1.0, 0.0]);
        let mid = interpolate_stereo(&q, 0.5);
        assert!((mid[0] - 0.5).abs() < 1e-6);
        assert!((mid[1] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn normalizes_legacy_mpv_wasapi_device_prefix() {
        assert_eq!(normalize_wasapi_device_id(None), None);
        assert_eq!(normalize_wasapi_device_id(Some("")), None);
        assert_eq!(normalize_wasapi_device_id(Some("auto")), None);
        assert_eq!(normalize_wasapi_device_id(Some("wasapi/")), None);
        assert_eq!(normalize_wasapi_device_id(Some("wasapi/auto")), None);
        assert_eq!(
            normalize_wasapi_device_id(Some("wasapi/{0.0.0.00000000}.{abc-123}")),
            Some("{0.0.0.00000000}.{abc-123}".to_string())
        );
        assert_eq!(
            normalize_wasapi_device_id(Some("{0.0.0.00000000}.{abc-123}")),
            Some("{0.0.0.00000000}.{abc-123}".to_string())
        );
        assert_eq!(
            normalize_wasapi_device_id(Some("wasapi/{e9c40844-1234-5678-9abc-def012345678}")),
            Some("{0.0.0.00000000}.{e9c40844-1234-5678-9abc-def012345678}".to_string())
        );
    }

    #[test]
    fn list_wasapi_devices_succeeds_without_panicking() {
        let devs = list_wasapi_devices();
        // Should return clean OutputDevice entries on Windows hosts (empty only on headless VM with no audio endpoint).
        for d in &devs {
            assert!(!d.id.is_empty());
            assert!(!d.name.is_empty());
        }
    }

    #[test]
    fn fade_step_per_frame_distinguishes_smooth_pause_fade_and_instant_anticlick() {
        let sr = 48_000;
        let instant = fade_step_per_frame(sr, false, true);
        let smooth_out = fade_step_per_frame(sr, false, false);
        let smooth_in = fade_step_per_frame(sr, true, false);
        assert!(instant > smooth_in);
        assert!(smooth_in > smooth_out);
        assert!(((1.0 / instant) - 240.0).abs() < 1.0);
        assert!(((1.0 / smooth_in) - 6_720.0).abs() < 1.0);
        assert!(((1.0 / smooth_out) - 8_640.0).abs() < 1.0);
    }

    #[test]
    fn smooth_level_envelope_attacks_faster_than_it_releases() {
        let risen = smooth_level_envelope(0.0, 1.0);
        let fallen = smooth_level_envelope(1.0, 0.0);
        assert!((risen - 0.55).abs() < 1e-6);
        assert!((fallen - 0.82).abs() < 1e-6);
        assert!(risen > (1.0 - fallen));
        assert_eq!(smooth_level_envelope(0.5, 5.0), 1.0);
        assert!((smooth_level_envelope(0.5, -2.0) - 0.05).abs() < 1e-6);
    }
}
