//! Native Rust + WinHTTP + Windows Media Foundation AAC + WASAPI fMP4 audio streaming engine.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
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
enum TrackSource {
    Remote {
        stream_url: String,
        user_agent: String,
    },
    LocalFile {
        path: PathBuf,
    },
}

impl TrackSource {
    fn alt_url(&self) -> Option<String> {
        match self {
            Self::Remote { stream_url, .. } => second_host(stream_url),
            Self::LocalFile { .. } => None,
        }
    }
}

#[derive(Clone)]
struct CachedTrackIndex {
    source: TrackSource,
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

    pub fn clear_cache(&self) {
        self.shared
            .index_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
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
                                    let alt_url = idx.source.alt_url();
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
                                    let _ = fallback_tx.send(NativeEngineEvent::Failed {
                                        generation,
                                        video_id,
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
                                debug!("native audio unavailable for {video_id}: {reason}");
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
                let was_local = matches!(track.index.source, TrackSource::LocalFile { .. });
                let vid = track.video_id.clone();
                let gen_id = track.generation;
                if is_http_403 && failed_client == "VISIONOS" {
                    client.mark_visionos_audio_throttled();
                }
                if is_http_403 && failed_client == "WEB_REMIX" {
                    client.invalidate_js_solver();
                }
                if was_local {
                    warn!(
                        "local m4a read error for {vid}: {err_msg}; falling back to network stream"
                    );
                } else {
                    warn!(
                        "native fMP4 error from {failed_client} for {vid}: {err_msg}; trying alternate InnerTube profile"
                    );
                }
                shared.evict_cached(&vid);
                if !was_local && !track.tried_clients.contains(&failed_client) {
                    track.tried_clients.push(failed_client);
                }
                let resume_secs = track
                    .last_pushed_pts
                    .or(track.seek_target_secs)
                    .unwrap_or_else(|| status.position_smooth().as_secs_f64())
                    .max(0.0);
                let mut switched = false;
                while track.tried_clients.len() < 4 {
                    let skip: Vec<&str> = if was_local && track.tried_clients.is_empty() {
                        vec!["LOCAL_M4A"]
                    } else {
                        track.tried_clients.clone()
                    };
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
                    track.alt_url = new_idx.source.alt_url();
                    track.index = new_idx;
                    track.decoder = new_dec;
                    switched = true;
                    break;
                }
                if switched {
                    continue;
                }
                wasapi.stop();
                let _ = fallback_tx.send(NativeEngineEvent::Failed {
                    generation: gen_id,
                    video_id: vid,
                    reason: format!("native fMP4 stream failed: {err_msg}"),
                });
                wake_ui();
                active = None;
            }
        }
    }
}

/// Parses `moov` and `sidx` boxes from an offline fragmented MP4 `.m4a` file.
fn parse_local_fmp4_index(path: &Path, sidx_end_hint: Option<u64>) -> Result<CachedTrackIndex> {
    let mut file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let file_len = file.metadata()?.len();
    let max_header = file_len.min(4 * 1024 * 1024);
    let initial = sidx_end_hint
        .map(|e| e.saturating_add(1))
        .unwrap_or(262_144)
        .min(max_header);

    let mut header = Vec::new();
    let mut read_limit = initial;
    let mut found_meta: Option<AudioTrackMeta> = None;
    let mut found_frags: Option<Vec<Fragment>> = None;

    loop {
        if read_limit == 0 {
            break;
        }
        header.resize(usize::try_from(read_limit).unwrap_or(0), 0);
        file.seek(SeekFrom::Start(0))?;
        file.read_exact(&mut header)?;

        found_meta = None;
        found_frags = None;
        let mut at = 0usize;
        let mut saw_moof_or_mdat = false;
        while at + 8 <= header.len() {
            let Some(size32) = crate::video::be32(&header, at) else {
                break;
            };
            let size = usize::try_from(size32).unwrap_or(0);
            if size < 8 {
                break;
            }
            if at + size > header.len() {
                break;
            }
            let kind = &header[at + 4..at + 8];
            let body = &header[at + 8..at + size];
            if kind == b"moov" {
                found_meta = parse_aac_track(body);
            } else if kind == b"sidx" {
                let after = (at + size) as u64;
                found_frags = parse_index(body, after).filter(|f| !f.is_empty());
            } else if kind == b"moof" || kind == b"mdat" {
                saw_moof_or_mdat = true;
                break;
            }
            at += size;
        }

        if (found_meta.is_some() && found_frags.is_some())
            || saw_moof_or_mdat
            || read_limit >= max_header
        {
            break;
        }
        read_limit = (read_limit.saturating_mul(2)).min(max_header);
    }

    let meta = found_meta.ok_or_else(|| anyhow!("missing mp4a AAC moov box in local m4a"))?;
    let fragments = found_frags.ok_or_else(|| anyhow!("missing sidx fragments in local m4a"))?;
    let duration_ms = meta
        .duration_secs
        .map(|s| (s * 1000.0).round() as u64)
        .or_else(|| {
            let last = fragments.last()?;
            let avg_dur = if fragments.len() >= 2 {
                (last.start - fragments[0].start) / (fragments.len() - 1) as f64
            } else {
                0.0
            };
            Some(((last.start + avg_dur) * 1000.0).round() as u64)
        });
    let bitrate = duration_ms
        .filter(|&ms| ms > 0)
        .map(|ms| file_len.saturating_mul(8_000) / ms)
        .unwrap_or(128_000);

    Ok(CachedTrackIndex {
        source: TrackSource::LocalFile {
            path: path.to_path_buf(),
        },
        client_name: "LOCAL_M4A",
        itag: None,
        bitrate,
        duration_ms,
        meta,
        fragments: Arc::new(fragments),
        cached_at: Instant::now(),
    })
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

    // Prefer verified local offline `.m4a` whenever available (0 network requests).
    if retry_skip_clients.is_empty()
        && let Some((local_path, sidx_end)) = crate::downloads::local_audio_for_playback(video_id)
    {
        match parse_local_fmp4_index(&local_path, sidx_end) {
            Ok(entry) => {
                if shared.active_gen.load(Ordering::Acquire) != generation
                    || shared.seek_seq.load(Ordering::Acquire) != seek_seq
                {
                    return Ok(None);
                }
                shared.put_cached(video_id.to_string(), entry.clone());
                return Ok(Some(entry));
            }
            Err(err) => {
                warn!(
                    "local m4a unreadable for {video_id} ({}): {err}; falling back to network",
                    local_path.display()
                );
            }
        }
    }

    let net_skip: Vec<&str> = retry_skip_clients
        .iter()
        .copied()
        .filter(|&c| c != "LOCAL_M4A")
        .collect();
    let stream: AudioFmp4Stream = if !net_skip.is_empty() {
        client
            .resolve_audio_fmp4_excluding(video_id, &net_skip)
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
        source: TrackSource::Remote {
            stream_url: effective_url,
            user_agent: stream.user_agent,
        },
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
    let fragments = Arc::clone(&track.index.fragments);

    // Offline local `.m4a`: read byte ranges directly from disk without WinHTTP.
    if let TrackSource::LocalFile { ref path } = track.index.source {
        if shared.active_gen.load(Ordering::Acquire) != gen_id
            || shared.seek_seq.load(Ordering::Acquire) != seq
        {
            return Ok(BatchResult::Aborted);
        }
        let cur_start = track.frag_idx;
        let first_frag = fragments[cur_start];
        let last_frag = fragments[batch_end - 1];
        let range_start = first_frag.offset;
        let byte_len = usize::try_from(last_frag.offset + u64::from(last_frag.size) - range_start)
            .context("local fragment batch size overflow")?;
        let mut rx_buf = vec![0u8; byte_len];
        let mut file = File::open(path).with_context(|| format!("open {}", path.display()))?;
        file.seek(SeekFrom::Start(range_start))?;
        file.read_exact(&mut rx_buf)?;
        drop(file);

        if shared.active_gen.load(Ordering::Acquire) != gen_id
            || shared.seek_seq.load(Ordering::Acquire) != seq
        {
            return Ok(BatchResult::Aborted);
        }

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
        return Ok(BatchResult::Done);
    }

    let TrackSource::Remote {
        ref stream_url,
        ref user_agent,
    } = track.index.source
    else {
        unreachable!()
    };
    let user_agent = user_agent.clone();
    let primary = stream_url.clone();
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

    fn mp4_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let len = (8 + body.len()) as u32;
        let mut out = Vec::with_capacity(8 + body.len());
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        out
    }

    fn build_synthetic_fmp4(frag_size: u32) -> Vec<u8> {
        let ftyp = mp4_box(b"ftyp", b"dash\0\0\0\0iso6mp41");

        // Minimal `mdhd` v0: version/flags(4) + ctime(4) + mtime(4) + timescale(4) + duration(4) + lang/predef(4)
        let mut mdhd_body = vec![0u8; 24];
        mdhd_body[12..16].copy_from_slice(&44_100u32.to_be_bytes());
        mdhd_body[16..20].copy_from_slice(&88_200u32.to_be_bytes());
        let mdhd = mp4_box(b"mdhd", &mdhd_body);

        // Minimal `mp4a` AudioSampleEntry: reserved(6) + data_ref_idx(2) + reserved(8) + channels(2) + sample_size(2) + predef(4) + sample_rate_16_16(4) + esds
        let mut mp4a_body = vec![0u8; 28];
        mp4a_body[16..18].copy_from_slice(&2u16.to_be_bytes());
        mp4a_body[18..20].copy_from_slice(&16u16.to_be_bytes());
        mp4a_body[24..28].copy_from_slice(&(44_100u32 << 16).to_be_bytes());
        // `esds` FullBox with ES_Descriptor(0x03) -> DecoderConfigDescriptor(0x04) -> DecoderSpecificInfo(0x05, ASC=[0x12, 0x10])
        let mut esds_body = vec![0, 0, 0, 0];
        let dsi = [0x05, 0x02, 0x12, 0x10];
        let mut dec = vec![0x04, (13 + dsi.len()) as u8];
        dec.extend_from_slice(&[0x40, 0x15, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        dec.extend_from_slice(&dsi);
        let mut es = vec![0x03, (3 + dec.len()) as u8, 0, 1, 0];
        es.extend_from_slice(&dec);
        esds_body.extend_from_slice(&es);
        mp4a_body.extend_from_slice(&mp4_box(b"esds", &esds_body));
        let mp4a = mp4_box(b"mp4a", &mp4a_body);

        let mut stsd_body = vec![0u8; 8];
        stsd_body[4..8].copy_from_slice(&1u32.to_be_bytes());
        stsd_body.extend_from_slice(&mp4a);
        let stsd = mp4_box(b"stsd", &stsd_body);
        let stbl = mp4_box(b"stbl", &stsd);
        let minf = mp4_box(b"minf", &stbl);
        // `hdlr` FullBox with handler_type = "soun" at offset 8..12.
        let mut hdlr_body = vec![0u8; 24];
        hdlr_body[8..12].copy_from_slice(b"soun");
        let hdlr = mp4_box(b"hdlr", &hdlr_body);
        let mut mdia_body = mdhd;
        mdia_body.extend_from_slice(&hdlr);
        mdia_body.extend_from_slice(&minf);
        let mdia = mp4_box(b"mdia", &mdia_body);
        let trak = mp4_box(b"trak", &mdia);

        // `trex` v0: version/flags(4) + track_id(4) + default_desc_idx(4) + default_duration(4) + default_size(4) + default_flags(4)
        let mut trex_body = vec![0u8; 24];
        trex_body[4..8].copy_from_slice(&1u32.to_be_bytes());
        trex_body[12..16].copy_from_slice(&1024u32.to_be_bytes());
        let mvex = mp4_box(b"mvex", &mp4_box(b"trex", &trex_body));

        let mut moov_body = trak;
        moov_body.extend_from_slice(&mvex);
        let moov = mp4_box(b"moov", &moov_body);

        // `sidx` v0 with 2 fragment references
        let mut sidx_body = vec![0u8; 24 + 24];
        sidx_body[8..12].copy_from_slice(&44_100u32.to_be_bytes());
        sidx_body[22..24].copy_from_slice(&2u16.to_be_bytes());
        // ref 0
        sidx_body[24..28].copy_from_slice(&frag_size.to_be_bytes());
        sidx_body[28..32].copy_from_slice(&44_100u32.to_be_bytes());
        // ref 1
        sidx_body[36..40].copy_from_slice(&frag_size.to_be_bytes());
        sidx_body[40..44].copy_from_slice(&44_100u32.to_be_bytes());
        let sidx = mp4_box(b"sidx", &sidx_body);

        let mut file = Vec::new();
        file.extend_from_slice(&ftyp);
        file.extend_from_slice(&moov);
        file.extend_from_slice(&sidx);
        let moof_payload = vec![0u8; (frag_size as usize).saturating_sub(8)];
        file.extend_from_slice(&mp4_box(b"moof", &moof_payload));
        file.extend_from_slice(&mp4_box(b"mdat", &moof_payload));
        file
    }

    #[test]
    fn parse_local_fmp4_index_reads_synthetic_m4a_offline() {
        let dir = std::env::current_dir()
            .expect("cwd")
            .join("target")
            .join(format!("test-tmp-egui38-m4a-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create dir");
        let path = dir.join("synthetic.m4a");
        let frag_size = 64u32;
        let bytes = build_synthetic_fmp4(frag_size);
        let expected_first_moof = bytes.len() - (frag_size as usize) * 2;
        std::fs::write(&path, &bytes).expect("write synthetic m4a");

        let idx = parse_local_fmp4_index(&path, Some((expected_first_moof - 1) as u64))
            .expect("parse local fmp4 index");
        assert!(matches!(idx.source, TrackSource::LocalFile { .. }));
        assert_eq!(idx.client_name, "LOCAL_M4A");
        assert_eq!(idx.meta.sample_rate, 44_100);
        assert_eq!(idx.meta.channels, 2);
        assert_eq!(idx.meta.audio_specific_config, vec![0x12, 0x10]);
        assert_eq!(idx.fragments.len(), 2);
        assert_eq!(idx.fragments[0].offset, expected_first_moof as u64);
        assert_eq!(idx.fragments[0].size, frag_size);
        assert_eq!(
            idx.fragments[1].offset,
            expected_first_moof as u64 + u64::from(frag_size)
        );
        assert_eq!(idx.duration_ms, Some(2_000));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore = "live network test using saved YouRust Premium session"]
    fn live_premium_web_remix_plays_itag_141() {
        let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
            .is_test(false)
            .try_init();

        let paths = yourust_platform::AppPaths::from_env().expect("AppPaths::from_env");
        let store = yourust_platform::SessionStore::new(&paths.data_dir);
        let (netscape, _) = store
            .load_netscape_cookies()
            .expect("load session cookies")
            .expect("saved YouRust session required");
        let auth = yourust_source::AuthCookies::from_netscape_text(&netscape)
            .expect("parse saved auth cookies");
        let page_id = crate::backend::load_saved_page_id(&crate::data_dir());
        let cache_dir = paths.cache_dir.join("player-js");

        let client = shared_stream_client();
        client.set_js_cache_dir(Some(cache_dir.clone()));
        client.set_high_quality(true);
        client.set_page_id(page_id.clone());
        client.set_auth_cookies(Some(auth.clone()));

        let track_id = std::env::var("YOURUST_TEST_TRACK_ID")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "w4nihuYVTW0".to_owned());

        let t0 = Instant::now();
        let first = client
            .resolve_audio_fmp4(&track_id)
            .expect("first resolve_audio_fmp4");
        let first_ms = t0.elapsed().as_millis();
        println!(
            "LIVE_RESOLVE_1: track={track_id} client={} itag={:?} bitrate={}bps sample_rate={}Hz page_id_set={} elapsed_ms={first_ms}",
            first.client_name,
            first.itag,
            first.bitrate,
            first.sample_rate,
            page_id.is_some()
        );

        let ytm = yourust_source::YtmClient::new(paths.cache_dir.join("ytm"));
        ytm.set_auth_cookies(Some(auth.clone()));
        if first.itag != Some(141) {
            if let Ok(channels) = yourust_source::MusicSource::list_account_channels(&ytm) {
                println!("ACCOUNT_CHANNELS_COUNT: {}", channels.len());
                for (i, ch) in channels.iter().enumerate() {
                    let has_pid = ch.page_id.is_some();
                    println!(
                        "  ch[{i}]: has_channel={} has_page_id={has_pid}",
                        ch.has_channel
                    );
                    if ch.page_id != page_id {
                        client.set_page_id(ch.page_id.clone());
                        client.set_auth_cookies(Some(auth.clone()));
                        if let Ok(alt) = client.resolve_audio_fmp4(&track_id) {
                            println!(
                                "  ch[{i}] resolve: client={} itag={:?} bitrate={}bps",
                                alt.client_name, alt.itag, alt.bitrate
                            );
                        }
                    }
                }
            }
            client.set_page_id(page_id);
            client.set_auth_cookies(Some(auth));
        }

        // Check .qjsbc cache files on disk and measure second resolve.
        if let Ok(rd) = std::fs::read_dir(&cache_dir) {
            for e in rd.flatten() {
                if let Ok(meta) = e.metadata() {
                    println!(
                        "JS_CACHE_FILE: {} bytes={}",
                        e.file_name().to_string_lossy(),
                        meta.len()
                    );
                }
            }
        }

        let t1 = Instant::now();
        let second = client
            .resolve_audio_fmp4(&track_id)
            .expect("second cached resolve_audio_fmp4");
        let second_ms = t1.elapsed().as_millis();
        println!(
            "LIVE_RESOLVE_2: client={} itag={:?} bitrate={}bps elapsed_ms={second_ms}",
            second.client_name, second.itag, second.bitrate
        );

        // Run muted real NativeAudioEngine playback for ~2.5s to capture real logs.
        let (ev_tx, ev_rx) = unbounded();
        let audio = crate::audio::spawn(
            0.0,
            true,
            crate::destination::Destination::default(),
            ev_tx,
            || {},
        );
        audio.send(crate::audio::AudioCmd::SetHighQuality(true));
        audio.send(crate::audio::AudioCmd::PlayTrack {
            generation: 1,
            video_id: track_id,
            title: "Live Premium Test".to_owned(),
            at: Duration::ZERO,
        });
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(6) {
            if let Ok(crate::audio::AudioEvent::Error(err)) =
                ev_rx.recv_timeout(Duration::from_millis(200))
            {
                panic!("live playback error: {err}");
            }
            if audio.status.playing.load(Ordering::Relaxed)
                && audio.status.position_ms.load(Ordering::Relaxed) >= 1200
            {
                break;
            }
        }
        println!(
            "LIVE_PLAYBACK_STATUS: playing={} pos_ms={} dur_ms={}",
            audio.status.playing.load(Ordering::Relaxed),
            audio.status.position_ms.load(Ordering::Relaxed),
            audio.status.duration_ms.load(Ordering::Relaxed)
        );
        audio.send(crate::audio::AudioCmd::Stop);
        std::thread::sleep(Duration::from_millis(200));
    }
}
