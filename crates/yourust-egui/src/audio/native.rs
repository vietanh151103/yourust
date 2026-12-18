//! Native Rust + WinHTTP + Windows Media Foundation AAC + WASAPI fMP4 audio streaming engine.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use crossbeam_channel::{Receiver, Sender, unbounded};
use log::{debug, info, warn};
use yourust_source::{AudioFmp4Stream, InnerTubeStreamClient, WinHttpTransport};

use super::mf_audio::{AudioTrackMeta, MfAacDecoder, parse_aac_track};
use super::wasapi::WasapiOutput;
use super::{AudioEvent, AudioStatus, shared_stream_client};
use crate::video::{
    Fragment, Sample, boxes, fragment_at, parse_index, parse_moof_samples, second_host,
};

const INDEX_CACHE_MAX_ENTRIES: usize = 16;
const INDEX_CACHE_TTL: Duration = Duration::from_secs(20 * 60);
const BATCH_FRAGMENTS: usize = 2;
/// Next fragment batch is only requested once WASAPI has less than ~2 s queued.
const RING_FETCH_THRESHOLD_FRAMES: usize = 48_000 * 2;

#[derive(Clone)]
struct CachedTrackIndex {
    stream_url: String,
    user_agent: String,
    client_name: &'static str,
    itag: Option<u32>,
    bitrate: u64,
    duration_ms: Option<u64>,
    meta: AudioTrackMeta,
    fragments: Arc<Vec<Fragment>>,
    cached_at: Instant,
}

/// Appends YouTube DASH `range={from}-{to}` query parameter matching `video/mod.rs` (no `Range:` header).
pub(crate) fn append_range_query(url: &str, from: u64, to: u64) -> String {
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}range={from}-{to}")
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
    FallbackToMpv {
        generation: u64,
        video_id: String,
        title: String,
        at: Duration,
        reason: String,
    },
}

struct PlaybackShared {
    active_gen: AtomicU64,
    seek_seq: AtomicU64,
    paused: AtomicBool,
    index_cache: Mutex<VecDeque<(String, CachedTrackIndex)>>,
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

    fn get_cached(&self, video_id: &str) -> Option<CachedTrackIndex> {
        let now = Instant::now();
        let mut guard = self.index_cache.lock().unwrap_or_else(|p| p.into_inner());
        guard.retain(|(_, entry)| now.duration_since(entry.cached_at) < INDEX_CACHE_TTL);
        guard
            .iter()
            .find(|(id, _)| id == video_id)
            .map(|(_, entry)| entry.clone())
    }

    fn evict_cached(&self, video_id: &str) {
        let mut guard = self.index_cache.lock().unwrap_or_else(|p| p.into_inner());
        guard.retain(|(id, _)| id != video_id);
    }

    fn put_cached(&self, video_id: String, entry: CachedTrackIndex) {
        let now = Instant::now();
        let mut guard = self.index_cache.lock().unwrap_or_else(|p| p.into_inner());
        guard
            .retain(|(id, e)| id != &video_id && now.duration_since(e.cached_at) < INDEX_CACHE_TTL);
        while guard.len() >= INDEX_CACHE_MAX_ENTRIES {
            guard.pop_front();
        }
        guard.push_back((video_id, entry));
    }
}

pub(crate) struct NativeAudioEngine {
    cmd_tx: Sender<EngineCmd>,
    wasapi: Arc<WasapiOutput>,
    shared: Arc<PlaybackShared>,
    pub fallback_rx: Receiver<NativeEngineEvent>,
    thread: Option<thread::JoinHandle<()>>,
}

impl NativeAudioEngine {
    pub fn spawn(
        status: Arc<AudioStatus>,
        events: Sender<AudioEvent>,
        wake_ui: Arc<dyn Fn() + Send + Sync>,
        initial_device: Option<String>,
    ) -> Result<Self> {
        let wasapi = Arc::new(WasapiOutput::spawn(
            Arc::clone(&status),
            events.clone(),
            Arc::clone(&wake_ui),
            initial_device,
        )?);
        let shared = Arc::new(PlaybackShared::new());
        let (cmd_tx, cmd_rx) = unbounded();
        let (fallback_tx, fallback_rx) = unbounded();

        let wasapi_bg = Arc::clone(&wasapi);
        let shared_bg = Arc::clone(&shared);
        let handle = thread::Builder::new()
            .name("yourust-audio-stream".to_owned())
            .spawn(move || {
                stream_worker_loop(
                    cmd_rx,
                    wasapi_bg,
                    shared_bg,
                    status,
                    events,
                    fallback_tx,
                    wake_ui,
                );
            })
            .context("failed to spawn native audio streaming thread")?;

        Ok(Self {
            cmd_tx,
            wasapi,
            shared,
            fallback_rx,
            thread: Some(handle),
        })
    }

    pub fn is_healthy(&self) -> bool {
        self.wasapi.is_alive()
    }

    pub fn play(&self, generation: u64, video_id: String, title: String, at: Duration) {
        self.shared.active_gen.store(generation, Ordering::Release);
        self.shared.seek_seq.fetch_add(1, Ordering::Release);
        self.shared.paused.store(false, Ordering::Relaxed);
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
        let _ = self.cmd_tx.send(EngineCmd::Seek { generation, at });
    }

    pub fn pause(&self) {
        self.shared.paused.store(true, Ordering::Relaxed);
        self.wasapi.set_playing(false);
        let _ = self.cmd_tx.send(EngineCmd::Pause);
    }

    pub fn resume(&self) {
        self.shared.paused.store(false, Ordering::Relaxed);
        self.wasapi.set_playing(true);
        let _ = self.cmd_tx.send(EngineCmd::Resume);
    }

    pub fn stop(&self) {
        self.shared.active_gen.store(0, Ordering::Release);
        self.shared.seek_seq.fetch_add(1, Ordering::Release);
        self.shared.paused.store(false, Ordering::Relaxed);
        self.wasapi.stop();
        let _ = self.cmd_tx.send(EngineCmd::Stop);
    }

    pub fn set_device(&self, device_id: Option<String>) {
        self.wasapi.set_device(device_id.clone());
        let _ = self.cmd_tx.send(EngineCmd::SetDevice);
    }
}

impl Drop for NativeAudioEngine {
    fn drop(&mut self) {
        self.shared.active_gen.store(0, Ordering::Release);
        self.shared.seek_seq.fetch_add(1, Ordering::Release);
        let _ = self.cmd_tx.send(EngineCmd::Shutdown);
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
    }
}

struct ActiveTrack {
    generation: u64,
    video_id: String,
    title: String,
    index: CachedTrackIndex,
    alt_url: Option<String>,
    frag_idx: usize,
    seek_target_secs: Option<f64>,
    decoder: MfAacDecoder,
    started_audio: bool,
    tried_clients: Vec<&'static str>,
    last_pushed_pts: Option<f64>,
}

fn stream_worker_loop(
    cmd_rx: Receiver<EngineCmd>,
    wasapi: Arc<WasapiOutput>,
    shared: Arc<PlaybackShared>,
    status: Arc<AudioStatus>,
    _events: Sender<AudioEvent>,
    fallback_tx: Sender<NativeEngineEvent>,
    wake_ui: Arc<dyn Fn() + Send + Sync>,
) {
    let client = shared_stream_client();
    let mut http: Option<WinHttpTransport> = None;
    let mut active: Option<ActiveTrack> = None;

    loop {
        // Process pending commands; if no active stream, block efficiently with 0% CPU.
        let throttled = active.as_ref().is_some_and(|t| {
            t.started_audio
                && t.frag_idx < t.index.fragments.len()
                && wasapi.queued_frames() >= RING_FETCH_THRESHOLD_FRAMES
        });
        let next_cmd = if throttled {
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
                    wasapi.stop();
                    continue;
                }
                EngineCmd::Pause | EngineCmd::Resume | EngineCmd::SetDevice => continue,
                EngineCmd::Play {
                    generation,
                    video_id,
                    title,
                    at,
                } => {
                    // Coalesce rapid track skips so only the latest Play starts decoding.
                    if shared.active_gen.load(Ordering::Acquire) != generation {
                        continue;
                    }
                    active = None;
                    let seek_seq = shared.seek_seq.load(Ordering::Acquire);
                    let transport = http.get_or_insert_with(WinHttpTransport::new);

                    match prepare_track(
                        &client,
                        transport,
                        &shared,
                        &video_id,
                        generation,
                        seek_seq,
                        &[],
                    ) {
                        Ok(Some(idx)) => {
                            let hq = client.high_quality();
                            info!(
                                "native audio ready: codec=aac bitrate={}kbps sample_rate={}Hz itag={} client={} high_quality={}",
                                idx.bitrate / 1000,
                                idx.meta.sample_rate,
                                idx.itag
                                    .map_or_else(|| "none".to_owned(), |i| i.to_string()),
                                idx.client_name,
                                hq
                            );
                            if let Some(ms) = idx.duration_ms.or_else(|| {
                                idx.meta.duration_secs.map(|s| (s * 1000.0).round() as u64)
                            }) {
                                if ms > 0 {
                                    status.stream_ms.store(ms, Ordering::Relaxed);
                                    status.duration_ms.store(ms, Ordering::Relaxed);
                                    wake_ui();
                                }
                            }
                            match MfAacDecoder::new(
                                idx.meta.sample_rate,
                                idx.meta.channels,
                                &idx.meta.audio_specific_config,
                            ) {
                                Ok(decoder) => {
                                    let secs = at.as_secs_f64();
                                    let frag_idx = fragment_at(&idx.fragments, secs);
                                    let alt_url = second_host(&idx.stream_url);
                                    let playing_now = !shared.paused.load(Ordering::Relaxed);
                                    let tried_clients = vec![idx.client_name];
                                    wasapi.reset_stream(
                                        generation,
                                        at.as_millis() as u64,
                                        decoder.output_sample_rate(),
                                        playing_now,
                                    );
                                    active = Some(ActiveTrack {
                                        generation,
                                        video_id,
                                        title,
                                        index: idx,
                                        alt_url,
                                        frag_idx,
                                        seek_target_secs: Some(secs),
                                        decoder,
                                        started_audio: false,
                                        tried_clients,
                                        last_pushed_pts: None,
                                    });
                                }
                                Err(err) => {
                                    let _ = fallback_tx.send(NativeEngineEvent::FallbackToMpv {
                                        generation,
                                        video_id,
                                        title,
                                        at,
                                        reason: format!("MF AAC init failed: {err}"),
                                    });
                                    wake_ui();
                                }
                            }
                        }
                        Ok(None) => {
                            // Superseded by a newer PlayTrack / Stop before init completed.
                            continue;
                        }
                        Err(reason) => {
                            if shared.active_gen.load(Ordering::Acquire) == generation {
                                debug!(
                                    "native audio unavailable for {video_id}: {reason}; falling back to libmpv2"
                                );
                                let _ = fallback_tx.send(NativeEngineEvent::FallbackToMpv {
                                    generation,
                                    video_id,
                                    title,
                                    at,
                                    reason,
                                });
                                wake_ui();
                            }
                        }
                    }
                    continue;
                }
                EngineCmd::Seek { generation, at } => {
                    if let Some(track) = active.as_mut() {
                        if track.generation == generation
                            && shared.active_gen.load(Ordering::Acquire) == generation
                        {
                            let secs = at.as_secs_f64();
                            track.decoder.flush();
                            track.frag_idx = fragment_at(&track.index.fragments, secs);
                            track.seek_target_secs = Some(secs);
                            track.last_pushed_pts = Some(secs);
                            track.started_audio = true;
                            let playing_now = !shared.paused.load(Ordering::Relaxed);
                            wasapi.reset_stream(
                                generation,
                                at.as_millis() as u64,
                                track.decoder.output_sample_rate(),
                                playing_now,
                            );
                        }
                    }
                    continue;
                }
            }
        }

        // Stream & decode next fragment batch for active track
        let Some(track) = active.as_mut() else {
            continue;
        };
        if shared.active_gen.load(Ordering::Acquire) != track.generation {
            active = None;
            continue;
        }
        if track.frag_idx >= track.index.fragments.len() {
            let mut tail = Vec::new();
            if track.decoder.drain_end(&mut tail).is_ok() && !tail.is_empty() {
                let ch = track.decoder.output_channels();
                let rate = track.decoder.output_sample_rate();
                let gen_id = track.generation;
                let _ = wasapi.push_pcm(gen_id, rate, ch, &tail, || {
                    shared.active_gen.load(Ordering::Acquire) != gen_id
                });
            }
            wasapi.mark_eos(track.generation);
            active = None;
            continue;
        }

        let seq_at_start = shared.seek_seq.load(Ordering::Acquire);
        let transport = http.get_or_insert_with(WinHttpTransport::new);

        let had_started = track.started_audio;
        match stream_batch(track, seq_at_start, transport, &shared, &wasapi) {
            Ok(BatchResult::Done) => {
                if !had_started && track.started_audio {
                    info!(
                        "playback started: codec=aac bitrate={}kbps sample_rate={}Hz itag={} high_quality={} engine=native-wasapi",
                        track.index.bitrate / 1000,
                        track.index.meta.sample_rate,
                        track
                            .index
                            .itag
                            .map_or_else(|| "none".to_owned(), |i| i.to_string()),
                        client.high_quality()
                    );
                }
            }
            Ok(BatchResult::Aborted) => {
                // New Seek / Play / Stop arrived: loop back immediately to handle it.
            }
            Err(err) => {
                if shared.active_gen.load(Ordering::Acquire) != track.generation
                    || shared.seek_seq.load(Ordering::Acquire) != seq_at_start
                {
                    continue;
                }
                let err_msg = err.to_string();
                let is_http_403 = err_msg.contains("HTTP 403");
                let failed_client = track.index.client_name;
                let vid = track.video_id.clone();
                let gen_id = track.generation;
                if is_http_403 && failed_client == "VISIONOS" {
                    client.mark_visionos_audio_throttled();
                }
                if is_http_403 && !track.started_audio {
                    client.mark_auth_stream_rejected();
                }
                warn!(
                    "native fMP4 error from {failed_client} for {vid}: {err_msg}; trying alternate InnerTube profile"
                );
                shared.evict_cached(&vid);
                if !track.tried_clients.contains(&failed_client) {
                    track.tried_clients.push(failed_client);
                }
                let resume_secs = track
                    .last_pushed_pts
                    .or(track.seek_target_secs)
                    .unwrap_or_else(|| status.position_smooth().as_secs_f64())
                    .max(0.0);
                let mut switched = false;
                while track.tried_clients.len() < 4 {
                    let skip: Vec<&str> = track.tried_clients.clone();
                    let Ok(Some(new_idx)) = prepare_track(
                        &client,
                        transport,
                        &shared,
                        &vid,
                        gen_id,
                        seq_at_start,
                        &skip,
                    ) else {
                        break;
                    };
                    if !track.tried_clients.contains(&new_idx.client_name) {
                        track.tried_clients.push(new_idx.client_name);
                    }
                    let Ok(new_dec) = MfAacDecoder::new(
                        new_idx.meta.sample_rate,
                        new_idx.meta.channels,
                        &new_idx.meta.audio_specific_config,
                    ) else {
                        continue;
                    };
                    if !track.started_audio {
                        let playing_now = !shared.paused.load(Ordering::Relaxed);
                        wasapi.reset_stream(
                            gen_id,
                            (resume_secs * 1000.0).round() as u64,
                            new_dec.output_sample_rate(),
                            playing_now,
                        );
                    }
                    info!(
                        "native audio switched profile {failed_client} -> {} at {resume_secs:.2}s",
                        new_idx.client_name
                    );
                    track.frag_idx = fragment_at(&new_idx.fragments, resume_secs);
                    track.seek_target_secs = Some(resume_secs);
                    track.alt_url = second_host(&new_idx.stream_url);
                    track.index = new_idx;
                    track.decoder = new_dec;
                    switched = true;
                    break;
                }
                if switched {
                    continue;
                }
                wasapi.stop();
                let _ = fallback_tx.send(NativeEngineEvent::FallbackToMpv {
                    generation: gen_id,
                    video_id: vid,
                    title: track.title.clone(),
                    at: Duration::from_secs_f64(resume_secs),
                    reason: format!("native fMP4 stream failed: {err_msg}"),
                });
                wake_ui();
                active = None;
            }
        }
    }
}

fn prepare_track(
    client: &Arc<InnerTubeStreamClient<WinHttpTransport>>,
    http: &WinHttpTransport,
    shared: &PlaybackShared,
    video_id: &str,
    generation: u64,
    seek_seq: u64,
    retry_skip_clients: &[&str],
) -> std::result::Result<Option<CachedTrackIndex>, String> {
    if retry_skip_clients.is_empty()
        && let Some(cached) = shared.get_cached(video_id)
    {
        if shared.active_gen.load(Ordering::Acquire) != generation
            || shared.seek_seq.load(Ordering::Acquire) != seek_seq
        {
            return Ok(None);
        }
        return Ok(Some(cached));
    }

    let stream: AudioFmp4Stream = if !retry_skip_clients.is_empty() {
        client
            .resolve_audio_fmp4_excluding(video_id, retry_skip_clients)
            .map_err(|e| format!("resolve_audio_fmp4_excluding: {e}"))?
    } else {
        client
            .resolve_audio_fmp4(video_id)
            .map_err(|e| format!("resolve_audio_fmp4: {e}"))?
    };

    if shared.active_gen.load(Ordering::Acquire) != generation
        || shared.seek_seq.load(Ordering::Acquire) != seek_seq
    {
        return Ok(None);
    }

    let (init_and_idx, effective_url) = fetch_init_and_index(http, &stream, || {
        shared.active_gen.load(Ordering::Acquire) != generation
            || shared.seek_seq.load(Ordering::Acquire) != seek_seq
    })
    .map_err(|e| format!("fetch init/sidx: {e}"))?;

    if shared.active_gen.load(Ordering::Acquire) != generation
        || shared.seek_seq.load(Ordering::Acquire) != seek_seq
    {
        return Ok(None);
    }

    let init_len = usize::try_from(stream.init_end + 1).unwrap_or(0);
    if init_and_idx.len() < init_len || stream.index.1 < stream.index.0 {
        return Err("truncated init/sidx response".to_string());
    }
    let init_slice = &init_and_idx[..init_len];
    let sidx_start = usize::try_from(stream.index.0).unwrap_or(init_len);
    let sidx_end = usize::try_from(stream.index.1 + 1)
        .unwrap_or(init_and_idx.len())
        .min(init_and_idx.len());
    if sidx_end <= sidx_start + 8 {
        return Err("sidx range too small".to_string());
    }
    let sidx_full = &init_and_idx[sidx_start..sidx_end];

    let moov_body = boxes(init_slice)
        .find(|(kind, _)| *kind == b"moov")
        .map(|(_, body)| body)
        .ok_or_else(|| "missing moov box in audio init segment".to_string())?;
    let meta = parse_aac_track(moov_body)
        .ok_or_else(|| "unsupported audio codec in moov (expected mp4a AAC)".to_string())?;

    let sidx_body = boxes(sidx_full)
        .find(|(kind, _)| *kind == b"sidx")
        .map(|(_, body)| body)
        .unwrap_or(&sidx_full[8..]);
    let fragments = parse_index(sidx_body, stream.index.1 + 1)
        .filter(|f| !f.is_empty())
        .ok_or_else(|| "failed to parse audio sidx index".to_string())?;

    let entry = CachedTrackIndex {
        stream_url: effective_url,
        user_agent: stream.user_agent,
        client_name: stream.client_name,
        itag: stream.itag,
        bitrate: stream.bitrate,
        duration_ms: stream.duration_ms,
        meta,
        fragments: Arc::new(fragments),
        cached_at: Instant::now(),
    };
    shared.put_cached(video_id.to_string(), entry.clone());
    Ok(Some(entry))
}

fn fetch_init_and_index(
    http: &WinHttpTransport,
    stream: &AudioFmp4Stream,
    abort: impl Fn() -> bool,
) -> Result<(Vec<u8>, String)> {
    let urls = std::iter::once(stream.url.clone()).chain(second_host(&stream.url));
    let mut last_err = anyhow!("no URL tried");

    for url in urls {
        if abort() {
            bail!("aborted");
        }
        let range_url = append_range_query(&url, 0, stream.index.1);
        let mut out = Vec::with_capacity(usize::try_from(stream.index.1 + 1).unwrap_or(4096));
        let headers = [("User-Agent", stream.user_agent.as_str())];
        match http.stream_bytes(&range_url, &headers, |chunk| {
            if abort() {
                return false;
            }
            out.extend_from_slice(chunk);
            true
        }) {
            Ok(status) if (200..300).contains(&status) && out.len() as u64 > stream.init_end => {
                return Ok((out, url));
            }
            Ok(status) => {
                last_err = anyhow!("HTTP {status} for init+sidx");
            }
            Err(err) => {
                last_err = anyhow!("{err}");
            }
        }
    }
    Err(last_err)
}

enum BatchResult {
    Done,
    Aborted,
}

fn stream_batch(
    track: &mut ActiveTrack,
    seq: u64,
    http: &WinHttpTransport,
    shared: &PlaybackShared,
    wasapi: &WasapiOutput,
) -> Result<BatchResult> {
    let batch_start = track.frag_idx;
    let total = track.index.fragments.len();
    if batch_start >= total {
        return Ok(BatchResult::Done);
    }
    // Use 1 fragment on the initial batch for instant startup, then 4-fragment ranges matching DASH chunks.
    let count = if track.started_audio {
        BATCH_FRAGMENTS
    } else {
        1
    };
    let batch_end = (batch_start + count).min(total);
    let gen_id = track.generation;
    let user_agent = track.index.user_agent.clone();
    let fragments = Arc::clone(&track.index.fragments);
    let primary = track.index.stream_url.clone();
    let alt = track.alt_url.clone();
    let urls = std::iter::once(primary).chain(alt);
    let mut last_err: Option<anyhow::Error> = None;

    for url in urls {
        if shared.active_gen.load(Ordering::Acquire) != gen_id
            || shared.seek_seq.load(Ordering::Acquire) != seq
        {
            return Ok(BatchResult::Aborted);
        }
        let cur_start = track.frag_idx;
        if cur_start >= batch_end {
            return Ok(BatchResult::Done);
        }

        let first_frag = fragments[cur_start];
        let last_frag = fragments[batch_end - 1];
        let range_start = first_frag.offset;
        let range_end = last_frag.offset + u64::from(last_frag.size) - 1;
        let range_url = append_range_query(&url, range_start, range_end);
        let headers = [("User-Agent", user_agent.as_str())];

        let mut rx_buf: Vec<u8> =
            Vec::with_capacity(usize::try_from(range_end - range_start + 1).unwrap_or(131_072));

        // Download first (no PCM pushes while the HTTP response is open), then decode.
        let res = http.stream_bytes(&range_url, &headers, |chunk| {
            if shared.active_gen.load(Ordering::Acquire) != gen_id
                || shared.seek_seq.load(Ordering::Acquire) != seq
            {
                return false;
            }
            rx_buf.extend_from_slice(chunk);
            true
        });

        if shared.active_gen.load(Ordering::Acquire) != gen_id
            || shared.seek_seq.load(Ordering::Acquire) != seq
        {
            return Ok(BatchResult::Aborted);
        }

        let ok_status = matches!(&res, Ok(status) if (200..300).contains(status));
        if ok_status {
            let mut samples_scratch: Vec<Sample> = Vec::with_capacity(256);
            let mut pcm_scratch: Vec<f32> = Vec::with_capacity(8_192);
            let mut consumed = 0usize;
            let mut cursor_frag = cur_start;
            while cursor_frag < batch_end {
                let frag_len = fragments[cursor_frag].size as usize;
                if rx_buf.len() < consumed + frag_len {
                    break;
                }
                let frag_bytes = &rx_buf[consumed..consumed + frag_len];
                decode_fragment(
                    frag_bytes,
                    track,
                    &mut samples_scratch,
                    &mut pcm_scratch,
                    wasapi,
                    || {
                        shared.active_gen.load(Ordering::Acquire) != gen_id
                            || shared.seek_seq.load(Ordering::Acquire) != seq
                    },
                )?;
                consumed += frag_len;
                cursor_frag += 1;
                track.frag_idx = cursor_frag;
                track.started_audio = true;
                if shared.active_gen.load(Ordering::Acquire) != gen_id
                    || shared.seek_seq.load(Ordering::Acquire) != seq
                {
                    return Ok(BatchResult::Aborted);
                }
            }
        }

        match res {
            Ok(status) if (200..300).contains(&status) && track.frag_idx > cur_start => {
                return Ok(BatchResult::Done);
            }
            Ok(status) => {
                last_err = Some(anyhow!(
                    "HTTP {status} for fragment batch {cur_start}..{batch_end}"
                ));
            }
            Err(err) => {
                last_err = Some(anyhow!("{err}"));
            }
        }
    }

    Err(last_err.unwrap_or_else(|| anyhow!("all stream hosts failed")))
}

fn decode_fragment(
    frag: &[u8],
    track: &mut ActiveTrack,
    samples: &mut Vec<Sample>,
    pcm: &mut Vec<f32>,
    wasapi: &WasapiOutput,
    abort: impl Fn() -> bool,
) -> Result<()> {
    samples.clear();
    let mut off = 0usize;
    while off + 8 <= frag.len() {
        let Some(sz) = crate::video::be32(frag, off).map(|v| v as usize) else {
            break;
        };
        if sz < 8 || off + sz > frag.len() {
            break;
        }
        if &frag[off + 4..off + 8] == b"moof" {
            let _ = parse_moof_samples(
                &frag[off + 8..off + sz],
                off,
                track.index.meta.timescale,
                track.index.meta.default_duration,
                track.index.meta.start,
                samples,
            );
        }
        off += sz;
    }

    if samples.is_empty() {
        return Ok(());
    }

    let frag_start_pts = samples[0].pts;
    let frag_end_pts = samples.last().map_or(frag_start_pts, |s| {
        s.pts
            + f64::from(track.index.meta.default_duration.max(1024))
                / f64::from(track.index.meta.timescale.max(1))
    });
    pcm.clear();
    for s in samples.iter() {
        if abort() {
            return Ok(());
        }
        let Some(frame_bytes) = frag.get(s.at..s.at + s.size) else {
            continue;
        };
        track.decoder.decode(frame_bytes, pcm)?;
    }

    if pcm.is_empty() {
        return Ok(());
    }

    let out_rate = track.decoder.output_sample_rate();
    let out_ch = track.decoder.output_channels().max(1);
    let mut slice: &[f32] = pcm;

    if let Some(seek_secs) = track.seek_target_secs.take() {
        let delta_secs = (seek_secs - frag_start_pts).max(0.0);
        if delta_secs > 0.005 {
            let skip_frames = (delta_secs * f64::from(out_rate)).round() as usize;
            let skip_samples = skip_frames.saturating_mul(out_ch as usize);
            if skip_samples < slice.len() {
                slice = &slice[skip_samples..];
            } else {
                slice = &[];
            }
        }
    }

    if !slice.is_empty() {
        let _ = wasapi.push_pcm(track.generation, out_rate, out_ch, slice, abort);
    }
    track.last_pushed_pts = Some(frag_end_pts);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_range_query_uses_query_param_not_range_header() {
        assert_eq!(
            append_range_query(
                "https://rr1.googlevideo.com/videoplayback?itag=140",
                0,
                1480
            ),
            "https://rr1.googlevideo.com/videoplayback?itag=140&range=0-1480"
        );
        assert_eq!(
            append_range_query("https://rr1.googlevideo.com/videoplayback", 1481, 65000),
            "https://rr1.googlevideo.com/videoplayback?range=1481-65000"
        );
    }
}
