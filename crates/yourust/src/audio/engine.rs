//! Cross-platform audio streaming engine coordinating `ParallelStreamBuffer` / `SegmentedStreamSource`,
//! `UnifiedAudioDecoder` (Symphonia + `rusty-opus` + `rubato`), and `RodioOutput` (full DSP chain).

use std::collections::VecDeque;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use crossbeam_channel::{Receiver, Sender, unbounded};
use log::{debug, info, warn};
use symphonia::core::io::MediaSource;
use yourust_source::{AudioFmp4Stream, DefaultHttpTransport, HttpTransport, StreamMediaKind};

use super::decoder::{DecodeStep, UnifiedAudioDecoder, parse_aac_track};
use super::output::RodioOutput;
use super::stream_buffer::{
    ParallelStreamBuffer, RangeMode, SegmentedStreamSource, SplicedFmp4Source, append_range_query,
    is_hls_url,
};
use super::{AudioEvent, AudioStatus, shared_stream_client};
use crate::video::{Fragment, boxes, fragment_at, parse_index, second_host};

const INDEX_CACHE_MAX_ENTRIES: usize = 16;
const INDEX_CACHE_TTL: Duration = Duration::from_secs(20 * 60);
/// Decode ahead until `RodioOutput` holds ~2 seconds of stereo PCM.
const RING_FETCH_THRESHOLD_SECS: usize = 2;

#[derive(Clone)]
struct CachedFmp4Index {
    stream_url: String,
    user_agent: String,
    client_name: &'static str,
    itag: Option<u32>,
    bitrate: u64,
    duration_ms: Option<u64>,
    init_bytes: Arc<[u8]>,
    fragments: Arc<Vec<Fragment>>,
    cached_at: Instant,
}

enum EngineCmd {
    Play {
        generation: u64,
        video_id: String,
        title: String,
        at: Duration,
    },
    Seek {
        generation: u64,
        at: Duration,
    },
    Pause,
    Resume,
    Stop,
    SetDevice,
    Shutdown,
}

pub(crate) enum NativeEngineEvent {
    Failed {
        generation: u64,
        video_id: String,
        reason: String,
    },
}

struct PlaybackShared {
    active_gen: AtomicU64,
    seek_seq: AtomicU64,
    paused: AtomicBool,
    index_cache: Mutex<VecDeque<(String, CachedFmp4Index)>>,
}

impl PlaybackShared {
    fn new() -> Self {
        Self {
            active_gen: AtomicU64::new(0),
            seek_seq: AtomicU64::new(0),
            paused: AtomicBool::new(false),
            index_cache: Mutex::new(VecDeque::new()),
        }
    }

    fn get_cached(&self, key: &str) -> Option<CachedFmp4Index> {
        let now = Instant::now();
        let mut guard = self.index_cache.lock().unwrap_or_else(|p| p.into_inner());
        guard.retain(|(_, entry)| now.duration_since(entry.cached_at) < INDEX_CACHE_TTL);
        guard
            .iter()
            .find(|(id, _)| id == key)
            .map(|(_, entry)| entry.clone())
    }

    fn evict_cached(&self, key: &str) {
        let mut guard = self.index_cache.lock().unwrap_or_else(|p| p.into_inner());
        guard.retain(|(id, _)| id != key);
    }

    fn put_cached(&self, key: String, entry: CachedFmp4Index) {
        let now = Instant::now();
        let mut guard = self.index_cache.lock().unwrap_or_else(|p| p.into_inner());
        guard.retain(|(id, e)| id != &key && now.duration_since(e.cached_at) < INDEX_CACHE_TTL);
        while guard.len() >= INDEX_CACHE_MAX_ENTRIES {
            guard.pop_front();
        }
        guard.push_back((key, entry));
    }
}

pub(crate) struct CrossPlatformAudioEngine {
    cmd_tx: Sender<EngineCmd>,
    output: Arc<RodioOutput>,
    shared: Arc<PlaybackShared>,
    pub fallback_rx: Receiver<NativeEngineEvent>,
    thread: Option<thread::JoinHandle<()>>,
}

impl CrossPlatformAudioEngine {
    pub fn spawn(
        status: Arc<AudioStatus>,
        events: Sender<AudioEvent>,
        wake_ui: Arc<dyn Fn() + Send + Sync>,
        initial_device: Option<String>,
    ) -> Result<Self> {
        let output = Arc::new(RodioOutput::spawn(
            Arc::clone(&status),
            events.clone(),
            Arc::clone(&wake_ui),
            initial_device,
        )?);
        let shared = Arc::new(PlaybackShared::new());
        let (cmd_tx, cmd_rx) = unbounded();
        let (fallback_tx, fallback_rx) = unbounded();

        let out_bg = Arc::clone(&output);
        let shared_bg = Arc::clone(&shared);
        let handle = thread::Builder::new()
            .name("yourust-audio-stream".to_owned())
            .spawn(move || {
                stream_worker_loop(cmd_rx, out_bg, shared_bg, status, fallback_tx, wake_ui);
            })
            .context("failed to spawn cross-platform audio streaming thread")?;

        Ok(Self {
            cmd_tx,
            output,
            shared,
            fallback_rx,
            thread: Some(handle),
        })
    }

    pub fn is_healthy(&self) -> bool {
        self.output.is_alive()
    }

    pub fn play(&self, generation: u64, video_id: String, title: String, at: Duration) {
        self.shared.active_gen.store(generation, Ordering::Release);
        self.shared.seek_seq.fetch_add(1, Ordering::Release);
        self.shared.paused.store(false, Ordering::Relaxed);
        // Clear any leftover PCM from the previous track immediately so hot Song <-> Video
        // swaps (which skip `AudioCmd::Stop`) cannot keep advancing `position_ms` ahead of
        // `at` while `open_track` resolves the replacement stream.
        self.output
            .reset_stream(generation, at.as_millis() as u64, false);
        let _ = self.cmd_tx.send(EngineCmd::Play {
            generation,
            video_id,
            title,
            at,
        });
    }

    pub fn seek(&self, generation: u64, at: Duration) {
        if generation == 0 || self.shared.active_gen.load(Ordering::Acquire) != generation {
            return;
        }
        self.shared.seek_seq.fetch_add(1, Ordering::Release);
        // Reset output queue immediately so pre-seek PCM cannot overwrite `position_ms`
        // back to the old timestamp while `perform_seek` runs over HTTP.
        let playing_now = !self.shared.paused.load(Ordering::Relaxed);
        self.output
            .reset_stream(generation, at.as_millis() as u64, playing_now);
        let _ = self.cmd_tx.send(EngineCmd::Seek { generation, at });
    }

    pub fn pause(&self) {
        self.shared.paused.store(true, Ordering::Relaxed);
        self.output.set_playing(false);
        let _ = self.cmd_tx.send(EngineCmd::Pause);
    }

    pub fn resume(&self) {
        self.shared.paused.store(false, Ordering::Relaxed);
        self.output.set_playing(true);
        let _ = self.cmd_tx.send(EngineCmd::Resume);
    }

    pub fn stop(&self) {
        self.shared.active_gen.store(0, Ordering::Release);
        self.shared.seek_seq.fetch_add(1, Ordering::Release);
        self.shared.paused.store(false, Ordering::Relaxed);
        self.output.stop();
        let _ = self.cmd_tx.send(EngineCmd::Stop);
    }

    pub fn set_device(&self, device_id: Option<String>) {
        self.output.set_device(device_id);
        let _ = self.cmd_tx.send(EngineCmd::SetDevice);
    }

    pub fn clear_cache(&self) {
        self.shared
            .index_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
    }
}

impl Drop for CrossPlatformAudioEngine {
    fn drop(&mut self) {
        self.shared.active_gen.store(0, Ordering::Release);
        self.shared.seek_seq.fetch_add(1, Ordering::Release);
        let _ = self.cmd_tx.send(EngineCmd::Shutdown);
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
    }
}

enum TrackKind {
    /// Fragmented MP4 AAC/ALAC with cached `init_bytes` + `sidx` for O(1) parallel seeks.
    DashFmp4 { index: CachedFmp4Index },
    /// Local offline audio file (`.m4a`, `.mp3`, `.flac`, `.ogg`, `.wav`, etc.).
    LocalFile,
    /// Standard direct HTTP stream (`.mp3`, `.flac`, WebM Opus, SoundCloud, etc.) via 4-worker buffer.
    DirectHttp { client_name: &'static str },
    /// HLS `.m3u8` segmented stream via 4-worker segment buffer.
    Hls {
        manifest_url: String,
        user_agent: String,
    },
}

struct ActiveTrack {
    generation: u64,
    video_id: String,
    #[allow(dead_code)]
    title: String,
    kind: TrackKind,
    decoder: UnifiedAudioDecoder,
    start_ms: u64,
    seek_skip_frames: usize,
    started_audio: bool,
    tried_clients: Vec<&'static str>,
    last_pushed_pts: Option<f64>,
    pts_offset_secs: f64,
    known_duration_ms: Option<u64>,
    bitrate_bps: u64,
    itag: Option<u32>,
}

fn stream_worker_loop(
    cmd_rx: Receiver<EngineCmd>,
    output: Arc<RodioOutput>,
    shared: Arc<PlaybackShared>,
    status: Arc<AudioStatus>,
    fallback_tx: Sender<NativeEngineEvent>,
    wake_ui: Arc<dyn Fn() + Send + Sync>,
) {
    let http: Arc<dyn HttpTransport> = Arc::new(DefaultHttpTransport::new());
    let mut active: Option<ActiveTrack> = None;
    let mut pcm_scratch: Vec<f32> = Vec::with_capacity(16_384);

    let mut pending_cmd: Option<EngineCmd> = None;

    loop {
        let out_rate = output.output_sample_rate();
        let threshold_frames = out_rate as usize * RING_FETCH_THRESHOLD_SECS;
        let throttled = active
            .as_ref()
            .is_some_and(|t| t.started_audio && output.queued_frames() >= threshold_frames);

        let next_cmd = if pending_cmd.is_some() {
            pending_cmd.take()
        } else if throttled {
            match cmd_rx.recv_timeout(Duration::from_millis(35)) {
                Ok(c) => Some(c),
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => continue,
                Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
            }
        } else if active.is_some() {
            cmd_rx.try_recv().ok()
        } else {
            match cmd_rx.recv() {
                Ok(c) => Some(c),
                Err(_) => break,
            }
        };

        if let Some(cmd) = next_cmd {
            match cmd {
                EngineCmd::Shutdown => break,
                EngineCmd::Stop => {
                    active = None;
                    output.stop();
                    continue;
                }
                EngineCmd::Pause | EngineCmd::Resume | EngineCmd::SetDevice => continue,
                EngineCmd::Play {
                    generation,
                    video_id,
                    title,
                    at,
                } => {
                    if shared.active_gen.load(Ordering::Acquire) != generation {
                        continue;
                    }
                    active = None;
                    let seek_seq = shared.seek_seq.load(Ordering::Acquire);
                    match open_track(
                        &http,
                        &shared,
                        &video_id,
                        &title,
                        generation,
                        seek_seq,
                        at,
                        out_rate,
                        &[],
                    ) {
                        Ok(Some(track)) => {
                            let ms = track
                                .known_duration_ms
                                .or_else(|| track.decoder.duration_ms());
                            if let Some(d) = ms.filter(|&d| d > 0) {
                                status.stream_ms.store(d, Ordering::Relaxed);
                                status.duration_ms.store(d, Ordering::Relaxed);
                                wake_ui();
                            }
                            let playing_now = !shared.paused.load(Ordering::Relaxed);
                            status.set_position(track.start_ms);
                            output.reset_stream(generation, track.start_ms, playing_now);
                            active = Some(track);
                        }
                        Ok(None) => continue,
                        Err(reason) => {
                            if shared.active_gen.load(Ordering::Acquire) == generation {
                                debug!("audio open failed for {video_id}: {reason}");
                                let _ = fallback_tx.send(NativeEngineEvent::Failed {
                                    generation,
                                    video_id,
                                    reason,
                                });
                                wake_ui();
                            }
                        }
                    }
                    continue;
                }
                EngineCmd::Seek {
                    mut generation,
                    mut at,
                } => {
                    // Coalesce rapid scrub seeks to execute only the latest target.
                    while let Ok(queued) = cmd_rx.try_recv() {
                        match queued {
                            EngineCmd::Seek {
                                generation: g2,
                                at: a2,
                            } => {
                                generation = g2;
                                at = a2;
                            }
                            other => {
                                pending_cmd = Some(other);
                                break;
                            }
                        }
                    }
                    if pending_cmd.is_some() {
                        continue;
                    }
                    if let Some(track) = active.as_mut()
                        && track.generation == generation
                        && shared.active_gen.load(Ordering::Acquire) == generation
                    {
                        let seq_before = shared.seek_seq.load(Ordering::Acquire);
                        let playing_now = !shared.paused.load(Ordering::Relaxed);
                        if let Err(err) = perform_seek(track, at, &http, out_rate) {
                            warn!("audio seek failed for {}: {err}", track.video_id);
                        }
                        if shared.active_gen.load(Ordering::Acquire) == generation
                            && shared.seek_seq.load(Ordering::Acquire) == seq_before
                        {
                            output.reset_stream(generation, at.as_millis() as u64, playing_now);
                        }
                    }
                    continue;
                }
            }
        }

        let Some(track) = active.as_mut() else {
            continue;
        };
        if shared.active_gen.load(Ordering::Acquire) != track.generation {
            active = None;
            continue;
        }
        let seq_at_start = shared.seek_seq.load(Ordering::Acquire);

        // Keep resampler rate matched if the user switched output devices mid-track.
        if track.decoder.output_sample_rate() != out_rate {
            let _ = track.decoder.set_output_rate(out_rate);
        }

        pcm_scratch.clear();
        match track.decoder.decode_next(&mut pcm_scratch) {
            Ok(DecodeStep::Decoded(pts_opt)) => {
                if shared.active_gen.load(Ordering::Acquire) != track.generation
                    || shared.seek_seq.load(Ordering::Acquire) != seq_at_start
                {
                    continue;
                }
                if let Some(pts) = pts_opt {
                    let abs_pts =
                        if track.pts_offset_secs > 0.0 && pts < track.pts_offset_secs * 0.5 {
                            track.pts_offset_secs + pts
                        } else {
                            pts
                        };
                    track.last_pushed_pts = Some(abs_pts);
                }
                let mut slice: &[f32] = &pcm_scratch;
                if track.seek_skip_frames > 0 {
                    let avail_frames = slice.len() / 2;
                    let skip = track.seek_skip_frames.min(avail_frames);
                    track.seek_skip_frames -= skip;
                    slice = &slice[skip * 2..];
                }
                if !slice.is_empty() {
                    let gen_id = track.generation;
                    let pushed = output.push_stereo(gen_id, slice, || {
                        shared.active_gen.load(Ordering::Acquire) != gen_id
                            || shared.seek_seq.load(Ordering::Acquire) != seq_at_start
                    });
                    if pushed && !track.started_audio {
                        track.started_audio = true;
                        let client = shared_stream_client();
                        info!(
                            "playback started: codec={} bitrate={}kbps sample_rate={}Hz itag={} high_quality={} engine=rodio-symphonia",
                            track.decoder.codec_name(),
                            track.bitrate_bps / 1000,
                            track.decoder.src_sample_rate(),
                            track
                                .itag
                                .map_or_else(|| "none".to_owned(), |i| i.to_string()),
                            client.high_quality()
                        );
                    }
                }
            }
            Ok(DecodeStep::Eof) => {
                if !pcm_scratch.is_empty() {
                    let gen_id = track.generation;
                    let _ = output.push_stereo(gen_id, &pcm_scratch, || {
                        shared.active_gen.load(Ordering::Acquire) != gen_id
                    });
                }
                output.mark_eos(track.generation);
                active = None;
            }
            Err(err) => {
                if shared.active_gen.load(Ordering::Acquire) != track.generation
                    || shared.seek_seq.load(Ordering::Acquire) != seq_at_start
                {
                    continue;
                }
                let err_msg = err.to_string();
                let is_403 = err_msg.contains("HTTP 403");
                let failed_client = match &track.kind {
                    TrackKind::DashFmp4 { index } => index.client_name,
                    TrackKind::DirectHttp { client_name } => *client_name,
                    TrackKind::LocalFile => "LOCAL",
                    TrackKind::Hls { .. } => "HLS",
                };
                let client = shared_stream_client();
                if is_403 && failed_client == "VISIONOS" {
                    client.mark_visionos_audio_throttled();
                }
                if is_403 && failed_client == "WEB_REMIX" {
                    client.invalidate_js_solver();
                }
                shared.evict_cached(&track.video_id);
                if !track.tried_clients.contains(&failed_client) {
                    track.tried_clients.push(failed_client);
                }

                let resume_secs = track
                    .last_pushed_pts
                    .unwrap_or_else(|| status.position_smooth().as_secs_f64())
                    .max(0.0);
                let vid = track.video_id.clone();
                let title = track.title.clone();
                let gen_id = track.generation;

                if track.tried_clients.len() < 4 && !vid.starts_with("http") {
                    warn!(
                        "audio stream error from {failed_client} for {vid}: {err_msg}; trying alternate profile"
                    );
                    if let Ok(Some(mut replacement)) = open_track(
                        &http,
                        &shared,
                        &vid,
                        &title,
                        gen_id,
                        seq_at_start,
                        Duration::from_secs_f64(resume_secs),
                        out_rate,
                        &track.tried_clients,
                    ) {
                        for c in &track.tried_clients {
                            if !replacement.tried_clients.contains(c) {
                                replacement.tried_clients.push(c);
                            }
                        }
                        replacement.started_audio = track.started_audio;
                        info!(
                            "audio switched profile {failed_client} -> {} at {resume_secs:.2}s",
                            replacement.tried_clients.first().copied().unwrap_or("alt")
                        );
                        active = Some(replacement);
                        continue;
                    }
                }

                output.stop();
                let _ = fallback_tx.send(NativeEngineEvent::Failed {
                    generation: gen_id,
                    video_id: vid,
                    reason: format!("audio stream failed: {err_msg}"),
                });
                wake_ui();
                active = None;
            }
        }
    }
}

fn perform_seek(
    track: &mut ActiveTrack,
    target: Duration,
    http: &Arc<dyn HttpTransport>,
    out_rate: u32,
) -> Result<()> {
    let target_secs = target.as_secs_f64().max(0.0);
    match &track.kind {
        TrackKind::DashFmp4 { index } => {
            let frag_idx = fragment_at(&index.fragments, target_secs);
            let frag = index.fragments[frag_idx];
            let buf = ParallelStreamBuffer::open_at(
                index.stream_url.clone(),
                index.user_agent.clone(),
                RangeMode::QueryParam,
                None,
                frag.offset,
                Arc::clone(http),
            );
            let spliced = SplicedFmp4Source::new(Arc::clone(&index.init_bytes), buf, frag.offset);
            let decoder = UnifiedAudioDecoder::open(Box::new(spliced), Some("mp4"), out_rate)?;
            let skip_secs = (target_secs - frag.start).max(0.0);
            track.decoder = decoder;
            track.seek_skip_frames = (skip_secs * f64::from(out_rate)).round() as usize;
            track.pts_offset_secs = frag.start;
            track.last_pushed_pts = Some(target_secs);
            Ok(())
        }
        TrackKind::Hls {
            manifest_url,
            user_agent,
        } => {
            let mut seg_src =
                SegmentedStreamSource::open_hls(manifest_url, user_agent, Arc::clone(http))
                    .map_err(|e| anyhow!(e))?;
            let landed_secs = seg_src.seek_to_time(target_secs);
            let decoder = UnifiedAudioDecoder::open(Box::new(seg_src), None, out_rate)?;
            let skip_secs = (target_secs - landed_secs).max(0.0);
            track.decoder = decoder;
            track.seek_skip_frames = (skip_secs * f64::from(out_rate)).round() as usize;
            track.pts_offset_secs = landed_secs;
            track.last_pushed_pts = Some(target_secs);
            Ok(())
        }
        TrackKind::LocalFile | TrackKind::DirectHttp { .. } => {
            let actual = track.decoder.seek(target)?;
            let skip_secs = (target_secs - actual).max(0.0);
            track.seek_skip_frames = (skip_secs * f64::from(out_rate)).round() as usize;
            track.pts_offset_secs = 0.0;
            track.last_pushed_pts = Some(target_secs);
            Ok(())
        }
    }
}

fn guess_ext_from_url(url: &str) -> Option<String> {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let ext = Path::new(path).extension()?.to_str()?.to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "mp3" | "m4a" | "mp4" | "aac" | "alac" | "flac" | "ogg" | "opus" | "webm" | "wav"
    )
    .then_some(ext)
}

#[allow(clippy::too_many_arguments)]
fn open_track(
    http: &Arc<dyn HttpTransport>,
    shared: &PlaybackShared,
    video_id: &str,
    title: &str,
    generation: u64,
    seek_seq: u64,
    at: Duration,
    out_rate: u32,
    skip_clients: &[&str],
) -> std::result::Result<Option<ActiveTrack>, String> {
    // 1. Offline local file (either explicit path or verified download entry).
    if skip_clients.is_empty() {
        let local_candidate = {
            let p = PathBuf::from(video_id);
            if p.is_file() {
                Some(p)
            } else {
                crate::downloads::local_audio_for_playback(video_id).map(|(path, _)| path)
            }
        };
        if let Some(path) = local_candidate {
            match open_local_file(path, generation, video_id, title, at, out_rate) {
                Ok(track) => return Ok(Some(track)),
                Err(err) => {
                    warn!("local audio unreadable for {video_id}: {err}; trying network");
                }
            }
        }
    }

    // 2. Direct HTTP / SoundCloud / HLS `.m3u8` URL.
    if video_id.starts_with("http://") || video_id.starts_with("https://") {
        let ua = "Mozilla/5.0 YouRust/2.3".to_string();
        if is_hls_url(video_id) {
            let mut seg_src = SegmentedStreamSource::open_hls(video_id, &ua, Arc::clone(http))?;
            let target_secs = at.as_secs_f64();
            let landed = if target_secs > 0.05 {
                seg_src.seek_to_time(target_secs)
            } else {
                0.0
            };
            let seg_dur_ms = seg_src
                .total_duration_secs()
                .map(|s| (s * 1000.0).round() as u64);
            let decoder = UnifiedAudioDecoder::open(Box::new(seg_src), None, out_rate)
                .map_err(|e| format!("HLS decoder init failed: {e}"))?;
            let known_duration_ms = decoder.duration_ms().or(seg_dur_ms);
            let skip_secs = (target_secs - landed).max(0.0);
            return Ok(Some(ActiveTrack {
                generation,
                video_id: video_id.to_string(),
                title: title.to_string(),
                kind: TrackKind::Hls {
                    manifest_url: video_id.to_string(),
                    user_agent: ua,
                },
                decoder,
                start_ms: at.as_millis() as u64,
                seek_skip_frames: (skip_secs * f64::from(out_rate)).round() as usize,
                started_audio: false,
                tried_clients: vec!["HLS"],
                last_pushed_pts: None,
                pts_offset_secs: landed,
                known_duration_ms,
                bitrate_bps: 0,
                itag: None,
            }));
        }

        let buf = ParallelStreamBuffer::open(
            video_id.to_string(),
            ua.clone(),
            RangeMode::Auto,
            None,
            Arc::clone(http),
        );
        let ext = guess_ext_from_url(video_id);
        let mut decoder = UnifiedAudioDecoder::open(Box::new(buf), ext.as_deref(), out_rate)
            .map_err(|e| format!("HTTP audio decoder init failed: {e}"))?;
        let mut skip_frames = 0usize;
        let mut start_ms = at.as_millis() as u64;
        if at.as_secs_f64() > 0.05 {
            match decoder.seek(at) {
                Ok(actual) => {
                    skip_frames = ((at.as_secs_f64() - actual).max(0.0) * f64::from(out_rate))
                        .round() as usize;
                }
                Err(err) => {
                    debug!(
                        "initial HTTP audio seek to {:.2}s failed ({err}); starting from 0:00",
                        at.as_secs_f64()
                    );
                    start_ms = 0;
                }
            }
        }
        let known_duration_ms = decoder.duration_ms();
        return Ok(Some(ActiveTrack {
            generation,
            video_id: video_id.to_string(),
            title: title.to_string(),
            kind: TrackKind::DirectHttp {
                client_name: "HTTP",
            },
            decoder,
            start_ms,
            seek_skip_frames: skip_frames,
            started_audio: false,
            tried_clients: vec!["HTTP"],
            last_pushed_pts: None,
            pts_offset_secs: 0.0,
            known_duration_ms,
            bitrate_bps: 0,
            itag: None,
        }));
    }

    // 3. YouTube Music InnerTube resolution: prefer fMP4 AAC (supports 256 kbps Premium `itag=141`).
    let client = shared_stream_client();
    let net_skip: Vec<&str> = skip_clients
        .iter()
        .copied()
        .filter(|&c| c != "LOCAL" && c != "HTTP" && c != "HLS")
        .collect();

    if let Some(cached) = net_skip
        .is_empty()
        .then(|| shared.get_cached(video_id))
        .flatten()
    {
        if shared.active_gen.load(Ordering::Acquire) != generation
            || shared.seek_seq.load(Ordering::Acquire) != seek_seq
        {
            return Ok(None);
        }
        match open_from_fmp4_index(
            http,
            cached.clone(),
            video_id,
            title,
            generation,
            at,
            out_rate,
        ) {
            Ok(track) => return Ok(Some(track)),
            Err(err) => {
                debug!(
                    "cached fMP4 open failed for {video_id} ({err}); evicting and retrying alternate profile"
                );
                shared.evict_cached(video_id);
                if err.contains("403") && cached.client_name == "VISIONOS" {
                    client.mark_visionos_audio_throttled();
                }
            }
        }
    }

    let mut tried_fmp4: Vec<&str> = net_skip.clone();
    for _ in 0..4 {
        if shared.active_gen.load(Ordering::Acquire) != generation
            || shared.seek_seq.load(Ordering::Acquire) != seek_seq
        {
            return Ok(None);
        }
        let fmp4_res = if tried_fmp4.is_empty() {
            client.resolve_audio_fmp4(video_id)
        } else {
            client.resolve_audio_fmp4_excluding(video_id, &tried_fmp4)
        };
        let Ok(stream) = fmp4_res else {
            break;
        };
        if !tried_fmp4.contains(&stream.client_name) {
            tried_fmp4.push(stream.client_name);
        }
        if shared.active_gen.load(Ordering::Acquire) != generation
            || shared.seek_seq.load(Ordering::Acquire) != seek_seq
        {
            return Ok(None);
        }
        match fetch_fmp4_index(http.as_ref(), &stream, || {
            shared.active_gen.load(Ordering::Acquire) != generation
                || shared.seek_seq.load(Ordering::Acquire) != seek_seq
        }) {
            Ok(index) => {
                match open_from_fmp4_index(
                    http,
                    index.clone(),
                    video_id,
                    title,
                    generation,
                    at,
                    out_rate,
                ) {
                    Ok(track) => {
                        info!(
                            "audio ready: codec=aac bitrate={}kbps itag={} client={} high_quality={}",
                            index.bitrate / 1000,
                            index
                                .itag
                                .map_or_else(|| "none".to_owned(), |i| i.to_string()),
                            index.client_name,
                            client.high_quality()
                        );
                        shared.put_cached(video_id.to_string(), index);
                        return Ok(Some(track));
                    }
                    Err(e) => {
                        debug!(
                            "fMP4 open failed on {} for {video_id} ({e}); trying next profile",
                            stream.client_name
                        );
                        if e.contains("403") {
                            if stream.client_name == "VISIONOS" {
                                client.mark_visionos_audio_throttled();
                            } else if stream.client_name == "WEB_REMIX" {
                                client.invalidate_js_solver();
                            }
                        }
                    }
                }
            }
            Err(e) => {
                debug!(
                    "fMP4 index fetch missed {video_id} on {} ({e}); trying next profile",
                    stream.client_name
                );
                if e.to_string().contains("403") && stream.client_name == "VISIONOS" {
                    client.mark_visionos_audio_throttled();
                }
            }
        }
    }

    // 4. Fallback: direct audio stream (WebM Opus `itag=251` via `rusty-opus` or HLS `.m3u8`).
    let direct = client
        .resolve_stream(video_id, StreamMediaKind::Audio)
        .map_err(|e| format!("resolve_stream failed: {e}"))?;

    if direct.is_hls || is_hls_url(&direct.stream_url) {
        let mut seg_src = SegmentedStreamSource::open_hls(
            &direct.stream_url,
            &direct.user_agent,
            Arc::clone(http),
        )?;
        let target_secs = at.as_secs_f64();
        let landed = if target_secs > 0.05 {
            seg_src.seek_to_time(target_secs)
        } else {
            0.0
        };
        let seg_dur_ms = seg_src
            .total_duration_secs()
            .map(|s| (s * 1000.0).round() as u64);
        let decoder = UnifiedAudioDecoder::open(Box::new(seg_src), None, out_rate)
            .map_err(|e| format!("HLS decoder init failed: {e}"))?;
        let known_duration_ms = decoder.duration_ms().or(seg_dur_ms);
        let skip_secs = (target_secs - landed).max(0.0);
        return Ok(Some(ActiveTrack {
            generation,
            video_id: video_id.to_string(),
            title: title.to_string(),
            kind: TrackKind::Hls {
                manifest_url: direct.stream_url,
                user_agent: direct.user_agent,
            },
            decoder,
            start_ms: at.as_millis() as u64,
            seek_skip_frames: (skip_secs * f64::from(out_rate)).round() as usize,
            started_audio: false,
            tried_clients: vec![direct.client_name],
            last_pushed_pts: None,
            pts_offset_secs: landed,
            known_duration_ms,
            bitrate_bps: direct.bitrate.unwrap_or(0),
            itag: direct.itag,
        }));
    }

    let hint_ext = match direct.itag {
        Some(249 | 250 | 251) => Some("webm".to_string()),
        Some(139 | 140 | 141) => Some("m4a".to_string()),
        _ => guess_ext_from_url(&direct.stream_url),
    };
    let buf = ParallelStreamBuffer::open(
        direct.stream_url.clone(),
        direct.user_agent.clone(),
        RangeMode::Auto,
        None,
        Arc::clone(http),
    );
    let mut decoder = UnifiedAudioDecoder::open(Box::new(buf), hint_ext.as_deref(), out_rate)
        .map_err(|e| format!("direct stream decoder init failed: {e}"))?;
    let mut skip_frames = 0usize;
    let mut start_ms = at.as_millis() as u64;
    if at.as_secs_f64() > 0.05 {
        match decoder.seek(at) {
            Ok(actual) => {
                skip_frames =
                    ((at.as_secs_f64() - actual).max(0.0) * f64::from(out_rate)).round() as usize;
            }
            Err(err) => {
                debug!(
                    "initial direct stream seek to {:.2}s failed ({err}); starting from 0:00",
                    at.as_secs_f64()
                );
                start_ms = 0;
            }
        }
    }
    let known_duration_ms = decoder.duration_ms();
    Ok(Some(ActiveTrack {
        generation,
        video_id: video_id.to_string(),
        title: title.to_string(),
        kind: TrackKind::DirectHttp {
            client_name: direct.client_name,
        },
        decoder,
        start_ms,
        seek_skip_frames: skip_frames,
        started_audio: false,
        tried_clients: vec![direct.client_name],
        last_pushed_pts: None,
        pts_offset_secs: 0.0,
        known_duration_ms,
        bitrate_bps: direct.bitrate.unwrap_or(0),
        itag: direct.itag,
    }))
}

fn open_from_fmp4_index(
    http: &Arc<dyn HttpTransport>,
    index: CachedFmp4Index,
    video_id: &str,
    title: &str,
    generation: u64,
    at: Duration,
    out_rate: u32,
) -> std::result::Result<ActiveTrack, String> {
    let target_secs = at.as_secs_f64().max(0.0);
    let frag_idx = fragment_at(&index.fragments, target_secs);
    let frag = index.fragments[frag_idx];
    let buf = ParallelStreamBuffer::open_at(
        index.stream_url.clone(),
        index.user_agent.clone(),
        RangeMode::QueryParam,
        None,
        frag.offset,
        Arc::clone(http),
    );
    let spliced = SplicedFmp4Source::new(Arc::clone(&index.init_bytes), buf, frag.offset);
    let decoder = UnifiedAudioDecoder::open(Box::new(spliced), Some("mp4"), out_rate)
        .map_err(|e| format!("fMP4 decoder init failed: {e}"))?;
    let skip_secs = (target_secs - frag.start).max(0.0);
    let bitrate_bps = index.bitrate;
    let itag = index.itag;
    let client_name = index.client_name;
    let known_duration_ms = decoder.duration_ms().or(index.duration_ms);
    Ok(ActiveTrack {
        generation,
        video_id: video_id.to_string(),
        title: title.to_string(),
        kind: TrackKind::DashFmp4 { index },
        decoder,
        start_ms: at.as_millis() as u64,
        seek_skip_frames: (skip_secs * f64::from(out_rate)).round() as usize,
        started_audio: false,
        tried_clients: vec![client_name],
        last_pushed_pts: None,
        pts_offset_secs: frag.start,
        known_duration_ms,
        bitrate_bps,
        itag,
    })
}

fn fetch_fmp4_index(
    http: &dyn HttpTransport,
    stream: &AudioFmp4Stream,
    abort: impl Fn() -> bool,
) -> Result<CachedFmp4Index> {
    let urls = std::iter::once(stream.url.clone()).chain(second_host(&stream.url));
    let mut last_err = anyhow!("no URL tried");

    for url in urls {
        if abort() {
            return Err(anyhow!("aborted"));
        }
        let target_len = usize::try_from(stream.index.1 + 1).unwrap_or(4096);
        let mut init_and_idx = Vec::with_capacity(target_len);
        let headers = [("User-Agent", stream.user_agent.as_str())];
        let mut tries = 0u32;
        let mut host_ok = false;

        while (init_and_idx.len() as u64) <= stream.index.1 {
            if abort() {
                return Err(anyhow!("aborted"));
            }
            let at = init_and_idx.len() as u64;
            let range_url = append_range_query(&url, at, stream.index.1);
            match http.stream_bytes_with_meta(
                &range_url,
                &headers,
                &mut |m| (200..300).contains(&m.status),
                &mut |chunk| {
                    if abort() {
                        return false;
                    }
                    init_and_idx.extend_from_slice(chunk);
                    true
                },
            ) {
                Ok(meta) if (200..300).contains(&meta.status) => {
                    if (init_and_idx.len() as u64) > stream.index.1 {
                        host_ok = true;
                        break;
                    }
                    tries += 1;
                    if tries >= 3 {
                        last_err = anyhow!(
                            "short init+sidx response ({} / {})",
                            init_and_idx.len(),
                            stream.index.1 + 1
                        );
                        break;
                    }
                }
                Ok(meta) => {
                    if meta.status == 403 && stream.client_name == "VISIONOS" {
                        shared_stream_client().mark_visionos_audio_throttled();
                    }
                    last_err = anyhow!("HTTP {} for init+sidx", meta.status);
                    break;
                }
                Err(err) => {
                    last_err = anyhow!("{err}");
                    tries += 1;
                    if tries >= 3 {
                        break;
                    }
                }
            }
        }

        if host_ok && (init_and_idx.len() as u64) > stream.init_end {
            let init_len = usize::try_from(stream.init_end + 1).unwrap_or(0);
            let init_slice = &init_and_idx[..init_len];
            let sidx_start = usize::try_from(stream.index.0).unwrap_or(init_len);
            let sidx_end = usize::try_from(stream.index.1 + 1)
                .unwrap_or(init_and_idx.len())
                .min(init_and_idx.len());
            if sidx_end <= sidx_start + 8 {
                last_err = anyhow!("sidx range too small");
                continue;
            }
            let moov_body = boxes(init_slice)
                .find(|(k, _)| *k == b"moov")
                .map(|(_, b)| b)
                .ok_or_else(|| anyhow!("missing moov box in audio init"))?;
            let meta_aac = parse_aac_track(moov_body)
                .ok_or_else(|| anyhow!("expected mp4a AAC track in moov"))?;
            let sidx_full = &init_and_idx[sidx_start..sidx_end];
            let sidx_body = boxes(sidx_full)
                .find(|(k, _)| *k == b"sidx")
                .map(|(_, b)| b)
                .unwrap_or(&sidx_full[8..]);
            let fragments = parse_index(sidx_body, stream.index.1 + 1)
                .filter(|f| !f.is_empty())
                .ok_or_else(|| anyhow!("failed to parse sidx index"))?;
            let duration_ms = stream
                .duration_ms
                .or_else(|| meta_aac.duration_secs.map(|s| (s * 1000.0).round() as u64));
            return Ok(CachedFmp4Index {
                stream_url: url,
                user_agent: stream.user_agent.clone(),
                client_name: stream.client_name,
                itag: stream.itag,
                bitrate: stream.bitrate,
                duration_ms,
                init_bytes: Arc::from(init_slice),
                fragments: Arc::new(fragments),
                cached_at: Instant::now(),
            });
        }
    }
    Err(last_err)
}

struct LocalMediaFile {
    file: File,
    len: u64,
}

impl Read for LocalMediaFile {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.file.read(buf)
    }
}

impl Seek for LocalMediaFile {
    fn seek(&mut self, style: SeekFrom) -> std::io::Result<u64> {
        self.file.seek(style)
    }
}

impl MediaSource for LocalMediaFile {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.len)
    }
}

fn open_local_file(
    path: PathBuf,
    generation: u64,
    video_id: &str,
    title: &str,
    at: Duration,
    out_rate: u32,
) -> std::result::Result<ActiveTrack, String> {
    let file = File::open(&path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let len = file
        .metadata()
        .map_err(|e| format!("stat {}: {e}", path.display()))?
        .len();
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase());
    let mut decoder = UnifiedAudioDecoder::open(
        Box::new(LocalMediaFile { file, len }),
        ext.as_deref(),
        out_rate,
    )
    .map_err(|e| format!("local decode init failed: {e}"))?;
    let mut skip_frames = 0usize;
    let mut start_ms = at.as_millis() as u64;
    if at.as_secs_f64() > 0.05 {
        match decoder.seek(at) {
            Ok(actual) => {
                skip_frames =
                    ((at.as_secs_f64() - actual).max(0.0) * f64::from(out_rate)).round() as usize;
            }
            Err(err) => {
                debug!(
                    "initial local seek to {:.2}s failed ({err}); starting from 0:00",
                    at.as_secs_f64()
                );
                start_ms = 0;
            }
        }
    }
    let known_duration_ms = decoder.duration_ms();
    let bitrate_bps = known_duration_ms
        .filter(|&ms| ms > 0)
        .map(|ms| len.saturating_mul(8_000) / ms)
        .unwrap_or(0);
    Ok(ActiveTrack {
        generation,
        video_id: video_id.to_string(),
        title: title.to_string(),
        kind: TrackKind::LocalFile,
        decoder,
        start_ms,
        seek_skip_frames: skip_frames,
        started_audio: false,
        tried_clients: vec!["LOCAL"],
        last_pushed_pts: None,
        pts_offset_secs: 0.0,
        known_duration_ms,
        bitrate_bps,
        itag: None,
    })
}
