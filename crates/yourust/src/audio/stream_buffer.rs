//! Parallel seek-aware HTTP audio stream buffer and HLS/DASH segment reader.
//!
//! - Uses 4 parallel worker threads per active stream.
//! - Block 0 is 64 KB for fast startup; subsequent blocks are 256 KB.
//! - Prioritizes the block at the current read/seek cursor and cancels stale transfers on seek.
//! - Supports both standard HTTP `Range: bytes=from-to` (SoundCloud / direct files) and YouTube
//!   query `?range=from-to` / `&range=from-to`, plus HLS `.m3u8` and DASH segment lists.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use log::{debug, warn};
use symphonia::core::io::MediaSource;
use url::Url;
use yourust_source::{HttpStreamMeta, HttpTransport};

use crate::video::{second_host, url_param};

/// Number of parallel worker threads pulling blocks or segments.
pub const WORKER_COUNT: usize = 4;
/// Size of block 0 (64 KB) for fast initial playback startup.
pub const FIRST_BLOCK_BYTES: usize = 64 * 1024;
/// Size of blocks `1..` (256 KB) for steady-state throughput.
pub const BLOCK_BYTES: usize = 256 * 1024;
/// Maximum number of blocks prefetched ahead of the cursor (~1 MiB lookahead).
const PREFETCH_WINDOW_BLOCKS: usize = 4;
/// Maximum resident blocks kept in memory (~16 MiB cap per stream).
const MAX_RESIDENT_BLOCKS: usize = 64;
/// Number of HLS/DASH segments prefetched ahead of the active segment.
const SEGMENT_PREFETCH_WINDOW: usize = 6;
/// Maximum resident HLS/DASH segments kept in memory.
const MAX_RESIDENT_SEGMENTS: usize = 16;
/// Retries per block/segment on transient HTTP errors before surfacing failure.
const MAX_BLOCK_RETRIES: u32 = 3;

/// Maps a byte offset to `(block_index, offset_within_block)`.
#[inline]
pub fn offset_to_block(pos: u64) -> (usize, usize) {
    if pos < FIRST_BLOCK_BYTES as u64 {
        (0, pos as usize)
    } else {
        let rem = pos - FIRST_BLOCK_BYTES as u64;
        let idx = 1 + (rem / BLOCK_BYTES as u64) as usize;
        let off = (rem % BLOCK_BYTES as u64) as usize;
        (idx, off)
    }
}

/// Returns the inclusive `(from, to)` byte range for `block_index`, clamped to `total_len` if known.
#[inline]
pub fn block_range(block_idx: usize, total_len: Option<u64>) -> Option<(u64, u64)> {
    let (start, size) = if block_idx == 0 {
        (0u64, FIRST_BLOCK_BYTES as u64)
    } else {
        let start = FIRST_BLOCK_BYTES as u64 + ((block_idx - 1) as u64) * BLOCK_BYTES as u64;
        (start, BLOCK_BYTES as u64)
    };
    if let Some(total) = total_len {
        if start >= total {
            return None;
        }
        let end = start.saturating_add(size - 1).min(total.saturating_sub(1));
        Some((start, end))
    } else {
        Some((start, start.saturating_add(size - 1)))
    }
}

/// Appends YouTube DASH `range={from}-{to}` query parameter safely (`?` vs `&`).
pub fn append_range_query(url: &str, from: u64, to: u64) -> String {
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}range={from}-{to}")
}

/// Selects how byte ranges are transmitted to the remote server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RangeMode {
    /// Detect automatically: query param for YouTube `googlevideo.com`, HTTP `Range` header otherwise.
    Auto,
    /// Standard HTTP `Range: bytes=from-to` header (SoundCloud, CDNs, direct audio files).
    HttpHeader,
    /// Query parameter `?range=from-to` / `&range=from-to` (YouTube DASH media URLs).
    QueryParam,
}

impl RangeMode {
    /// Resolves `Auto` into a concrete range mode for `url`.
    pub fn resolve_for_url(self, url: &str) -> Self {
        match self {
            Self::HttpHeader | Self::QueryParam => self,
            Self::Auto => {
                let lower = url.to_ascii_lowercase();
                if lower.contains(".googlevideo.com")
                    || (lower.contains("videoplayback") && lower.contains("itag="))
                {
                    Self::QueryParam
                } else {
                    Self::HttpHeader
                }
            }
        }
    }
}

/// Checks if a URL appears to reference an HLS `.m3u8` playlist.
pub fn is_hls_url(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    path.to_ascii_lowercase().ends_with(".m3u8")
}

/// Shared partial/completed block storage so readers can wake as soon as initial bytes arrive.
struct BlockData {
    start: u64,
    bytes: Vec<u8>,
    complete: bool,
}

struct BufferState {
    url: String,
    alt_url: Option<String>,
    user_agent: String,
    range_mode: RangeMode,
    range_supported: bool,
    sequential_owner: bool,
    cursor_offset: u64,
    cursor_block: usize,
    total_len: Option<u64>,
    blocks: HashMap<usize, BlockData>,
    in_flight: HashSet<usize>,
    last_http_status: Option<u16>,
    error: Option<String>,
    closed: bool,
}

struct BufferShared {
    state: Mutex<BufferState>,
    work_cv: Condvar,
    data_cv: Condvar,
    seek_epoch: AtomicU64,
    aborted_for_403: AtomicBool,
}

impl BufferShared {
    fn lock_state(&self) -> std::sync::MutexGuard<'_, BufferState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn evict_far_blocks(state: &mut BufferState) {
        if state.blocks.len() <= MAX_RESIDENT_BLOCKS {
            return;
        }
        let cursor = state.cursor_block;
        while state.blocks.len() > MAX_RESIDENT_BLOCKS {
            let victim = state
                .blocks
                .keys()
                .copied()
                .filter(|&idx| idx != 0 && idx != cursor && !state.in_flight.contains(&idx))
                .max_by_key(|&idx| idx.abs_diff(cursor));
            match victim {
                Some(idx) => {
                    state.blocks.remove(&idx);
                }
                None => break,
            }
        }
    }

    fn pick_next_block(state: &mut BufferState) -> Option<(usize, u64, u64, u64)> {
        if state.closed || !state.range_supported || state.error.is_some() {
            return None;
        }
        let cursor = state.cursor_block;
        // 1. Highest priority: cursor block itself.
        // 2. Next: lowest uncached block inside prefetch lookahead window.
        let end_block = cursor.saturating_add(PREFETCH_WINDOW_BLOCKS);
        for idx in cursor..=end_block {
            if state.in_flight.contains(&idx) {
                continue;
            }
            if state.blocks.get(&idx).is_some_and(|b| b.complete) {
                continue;
            }
            let Some((from, to)) = block_range(idx, state.total_len) else {
                // Past EOF
                break;
            };
            state.in_flight.insert(idx);
            let epoch = state.blocks.len() as u64;
            let _ = epoch;
            return Some((idx, from, to, 0));
        }
        None
    }

    fn is_stale(state: &BufferState, block_idx: usize) -> bool {
        if state.closed || !state.range_supported {
            return true;
        }
        let cur = state.cursor_block;
        block_idx.saturating_add(2) < cur
            || block_idx > cur.saturating_add(PREFETCH_WINDOW_BLOCKS + 4)
    }

    fn finish_block_ok(&self, idx: usize, from: u64, mut bytes: Vec<u8>, requested_len: u64) {
        let mut st = self.lock_state();
        st.in_flight.remove(&idx);
        let received = bytes.len() as u64;
        if received < requested_len && st.range_mode == RangeMode::QueryParam {
            let eof = from.saturating_add(received);
            st.total_len = Some(st.total_len.map_or(eof, |prev| prev.min(eof)));
        } else if received == 0 {
            let eof = from;
            st.total_len = Some(st.total_len.map_or(eof, |prev| prev.min(eof)));
        }
        if let Some(existing) = st.blocks.get_mut(&idx) {
            existing.start = from;
            existing.bytes = std::mem::take(&mut bytes);
            existing.complete = true;
        } else {
            st.blocks.insert(
                idx,
                BlockData {
                    start: from,
                    bytes,
                    complete: true,
                },
            );
        }
        Self::evict_far_blocks(&mut st);
        self.data_cv.notify_all();
        self.work_cv.notify_all();
    }

    fn publish_partial(&self, idx: usize, from: u64, chunk: &[u8]) {
        let mut st = self.lock_state();
        let entry = st.blocks.entry(idx).or_insert_with(|| BlockData {
            start: from,
            bytes: Vec::with_capacity(if idx == 0 {
                FIRST_BLOCK_BYTES
            } else {
                BLOCK_BYTES
            }),
            complete: false,
        });
        entry.bytes.extend_from_slice(chunk);
        if idx == st.cursor_block {
            self.data_cv.notify_all();
        }
    }
}

/// 4-worker seek-aware parallel HTTP audio stream buffer implementing `Read + Seek + MediaSource`.
pub struct ParallelStreamBuffer {
    shared: Arc<BufferShared>,
    pos: u64,
    workers: Vec<thread::JoinHandle<()>>,
}

impl ParallelStreamBuffer {
    /// Opens a parallel HTTP buffer with `WORKER_COUNT` (4) worker threads starting at byte `0`.
    pub fn open(
        url: String,
        user_agent: String,
        range_mode: RangeMode,
        known_len: Option<u64>,
        http: Arc<dyn HttpTransport>,
    ) -> Self {
        Self::open_at(url, user_agent, range_mode, known_len, 0, http)
    }

    /// Opens a parallel HTTP buffer positioned at `initial_offset` before spawning workers,
    /// avoiding wasted block-0 fetches when starting or seeking mid-stream.
    pub fn open_at(
        url: String,
        user_agent: String,
        range_mode: RangeMode,
        known_len: Option<u64>,
        initial_offset: u64,
        http: Arc<dyn HttpTransport>,
    ) -> Self {
        let resolved_mode = range_mode.resolve_for_url(&url);
        let clen_hint = known_len.or_else(|| {
            url_param(&url, "clen")
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|&n| n > 0)
        });
        let alt_url = second_host(&url);
        let (initial_block, _) = offset_to_block(initial_offset);
        let shared = Arc::new(BufferShared {
            state: Mutex::new(BufferState {
                url,
                alt_url,
                user_agent,
                range_mode: resolved_mode,
                range_supported: true,
                sequential_owner: false,
                cursor_offset: initial_offset,
                cursor_block: initial_block,
                total_len: clen_hint,
                blocks: HashMap::new(),
                in_flight: HashSet::new(),
                last_http_status: None,
                error: None,
                closed: false,
            }),
            work_cv: Condvar::new(),
            data_cv: Condvar::new(),
            seek_epoch: AtomicU64::new(0),
            aborted_for_403: AtomicBool::new(false),
        });

        let mut workers = Vec::with_capacity(WORKER_COUNT);
        for id in 0..WORKER_COUNT {
            let sh = Arc::clone(&shared);
            let tr = Arc::clone(&http);
            let spawned = thread::Builder::new()
                .name(format!("yourust-sbuf-{id}"))
                .spawn(move || worker_loop(id, sh, tr));
            if let Ok(handle) = spawned {
                workers.push(handle);
            }
        }

        Self {
            shared,
            pos: initial_offset,
            workers,
        }
    }

    /// Retargets the read cursor immediately (e.g., on `sidx` seek), aborting stale fetches.
    pub fn retarget(&mut self, offset: u64) {
        self.pos = offset;
        let (blk, _) = offset_to_block(offset);
        let mut st = self.shared.lock_state();
        st.cursor_offset = offset;
        if st.cursor_block != blk {
            st.cursor_block = blk;
            self.shared.seek_epoch.fetch_add(1, Ordering::Release);
            self.shared.work_cv.notify_all();
        }
    }

    /// Returns whether the server returned `HTTP 403` during a block fetch.
    #[allow(dead_code)]
    pub fn hit_http_403(&self) -> bool {
        self.shared.aborted_for_403.load(Ordering::Acquire)
    }

    /// Returns the last HTTP error message, if any.
    #[allow(dead_code)]
    pub fn last_error(&self) -> Option<String> {
        self.shared.lock_state().error.clone()
    }

    /// Current total stream length if known via `clen`, `Content-Range`, or EOF.
    #[allow(dead_code)]
    pub fn total_len(&self) -> Option<u64> {
        self.shared.lock_state().total_len
    }

    /// Signals all workers to stop cleanly without blocking callers.
    pub fn close(&self) {
        let mut st = self.shared.lock_state();
        st.closed = true;
        self.shared.work_cv.notify_all();
        self.shared.data_cv.notify_all();
    }
}

impl Drop for ParallelStreamBuffer {
    fn drop(&mut self) {
        self.close();
        for handle in self.workers.drain(..) {
            let _ = handle.join();
        }
    }
}

fn worker_loop(worker_id: usize, shared: Arc<BufferShared>, http: Arc<dyn HttpTransport>) {
    loop {
        let (block_idx, from, to, url, alt_url, user_agent, range_mode) = {
            let mut st = shared.lock_state();
            loop {
                if st.closed || st.error.is_some() || !st.range_supported {
                    return;
                }
                if let Some((idx, from, to, _)) = BufferShared::pick_next_block(&mut st) {
                    break (
                        idx,
                        from,
                        to,
                        st.url.clone(),
                        st.alt_url.clone(),
                        st.user_agent.clone(),
                        st.range_mode,
                    );
                }
                st = shared.work_cv.wait(st).unwrap_or_else(|p| p.into_inner());
            }
        };

        let requested_len = to.saturating_sub(from).saturating_add(1);
        let mut switched_to_sequential = false;
        let mut last_err: Option<String> = None;
        let mut last_status: Option<u16> = None;

        'retry: for attempt in 0..MAX_BLOCK_RETRIES {
            let active_url = if attempt > 0 {
                alt_url.as_deref().unwrap_or(url.as_str())
            } else {
                url.as_str()
            };
            let (req_url, range_header_owned) = match range_mode {
                RangeMode::QueryParam | RangeMode::Auto => {
                    (append_range_query(active_url, from, to), None)
                }
                RangeMode::HttpHeader => {
                    (active_url.to_string(), Some(format!("bytes={from}-{to}")))
                }
            };
            let mut headers: Vec<(&str, &str)> = Vec::with_capacity(2);
            if !user_agent.is_empty() {
                headers.push(("User-Agent", user_agent.as_str()));
            }
            if let Some(ref rh) = range_header_owned {
                headers.push(("Range", rh.as_str()));
            }

            let mut received_buf: Vec<u8> = Vec::new();
            let is_non_range_200 = Cell::new(false);
            let mut seq_cur_idx = 0usize;
            let mut seq_cur_start = 0u64;
            let mut seq_cur_cap = FIRST_BLOCK_BYTES;
            let mut seq_buf = Vec::with_capacity(FIRST_BLOCK_BYTES);
            let mut stale_abort = false;

            let res = http.stream_bytes_with_meta(
                &req_url,
                &headers,
                &mut |meta: &HttpStreamMeta| {
                    last_status = Some(meta.status);
                    if !(200..300).contains(&meta.status) {
                        return false;
                    }
                    let mut st = shared.lock_state();
                    st.last_http_status = Some(meta.status);
                    if let Some(total) = meta.content_range_total {
                        st.total_len = Some(total);
                    } else if range_mode == RangeMode::HttpHeader
                        && meta.status == 200
                        && block_idx == 0
                    {
                        // Server ignored Range header and sent full body; stream sequentially!
                        if let Some(cl) = meta.content_length {
                            st.total_len = Some(cl);
                        }
                        st.range_supported = false;
                        st.sequential_owner = true;
                        is_non_range_200.set(true);
                        shared.work_cv.notify_all();
                        debug!("stream_buffer[{worker_id}]: server returned HTTP 200 without range; switching to sequential blocks");
                    } else if block_idx == 0
                        && meta.status == 200
                        && range_mode == RangeMode::QueryParam
                        && st.total_len.is_none()
                    {
                        if let Some(cl) = meta.content_length
                            && cl > requested_len
                        {
                            st.total_len = Some(cl);
                        }
                    }
                    true
                },
                &mut |chunk: &[u8]| {
                    if is_non_range_200.get() {
                        if shared.lock_state().closed {
                            return false;
                        }
                        let mut slice = chunk;
                        while !slice.is_empty() {
                            let need = seq_cur_cap.saturating_sub(seq_buf.len());
                            let take = need.min(slice.len());
                            let part = &slice[..take];
                            seq_buf.extend_from_slice(part);
                            slice = &slice[take..];

                            if seq_buf.len() >= seq_cur_cap {
                                let completed = std::mem::replace(
                                    &mut seq_buf,
                                    Vec::with_capacity(BLOCK_BYTES),
                                );
                                {
                                    let mut st = shared.lock_state();
                                    st.blocks.insert(
                                        seq_cur_idx,
                                        BlockData {
                                            start: seq_cur_start,
                                            bytes: completed,
                                            complete: true,
                                        },
                                    );
                                    BufferShared::evict_far_blocks(&mut st);
                                    shared.data_cv.notify_all();
                                }
                                seq_cur_start = seq_cur_start.saturating_add(seq_cur_cap as u64);
                                seq_cur_idx += 1;
                                seq_cur_cap = BLOCK_BYTES;
                            } else {
                                shared.publish_partial(seq_cur_idx, seq_cur_start, part);
                            }
                        }
                        return true;
                    }

                    // Standard ranged block fetch (either `Range:` or `?range=`).
                    {
                        let st = shared.lock_state();
                        if BufferShared::is_stale(&st, block_idx) {
                            stale_abort = true;
                            return false;
                        }
                    }
                    received_buf.extend_from_slice(chunk);
                    shared.publish_partial(block_idx, from, chunk);
                    true
                },
            );

            if is_non_range_200.get() {
                switched_to_sequential = true;
                match res {
                    Ok(_) => {
                        let mut st = shared.lock_state();
                        if !seq_buf.is_empty() {
                            let end_off = seq_cur_start.saturating_add(seq_buf.len() as u64);
                            st.blocks.insert(
                                seq_cur_idx,
                                BlockData {
                                    start: seq_cur_start,
                                    bytes: seq_buf,
                                    complete: true,
                                },
                            );
                            st.total_len = Some(end_off);
                        } else {
                            st.total_len = Some(seq_cur_start);
                        }
                        st.in_flight.remove(&block_idx);
                        shared.data_cv.notify_all();
                        shared.work_cv.notify_all();
                    }
                    Err(e) => {
                        let mut st = shared.lock_state();
                        st.in_flight.remove(&block_idx);
                        st.error = Some(format!("sequential stream error: {e}"));
                        shared.data_cv.notify_all();
                    }
                }
                break 'retry;
            }

            if stale_abort {
                let mut st = shared.lock_state();
                st.in_flight.remove(&block_idx);
                // Remove incomplete partial block so it gets cleanly re-fetched if revisited.
                if st.blocks.get(&block_idx).is_some_and(|b| !b.complete) {
                    st.blocks.remove(&block_idx);
                }
                shared.work_cv.notify_all();
                break 'retry;
            }

            match res {
                Ok(meta) if (200..300).contains(&meta.status) => {
                    shared.finish_block_ok(block_idx, from, received_buf, requested_len);
                    last_err = None;
                    break 'retry;
                }
                Ok(meta) if meta.status == 416 => {
                    // Range Not Satisfiable -> clamp EOF to `from`.
                    let mut st = shared.lock_state();
                    st.in_flight.remove(&block_idx);
                    st.blocks.remove(&block_idx);
                    st.total_len = Some(st.total_len.map_or(from, |prev| prev.min(from)));
                    shared.data_cv.notify_all();
                    shared.work_cv.notify_all();
                    last_err = None;
                    break 'retry;
                }
                Ok(meta) if meta.status == 403 => {
                    shared.aborted_for_403.store(true, Ordering::Release);
                    last_err = Some(format!("HTTP 403 for block {block_idx} ({from}-{to})"));
                    break 'retry;
                }
                Ok(meta) => {
                    last_err = Some(format!(
                        "HTTP {} for block {block_idx} ({from}-{to})",
                        meta.status
                    ));
                }
                Err(err) => {
                    last_err = Some(format!("block {block_idx} transport error: {err}"));
                }
            }

            // Clear partial data before retrying the block.
            {
                let mut st = shared.lock_state();
                if st.blocks.get(&block_idx).is_some_and(|b| !b.complete) {
                    st.blocks.remove(&block_idx);
                }
            }
            if attempt + 1 < MAX_BLOCK_RETRIES {
                thread::sleep(Duration::from_millis(80 * u64::from(attempt + 1)));
            }
        }

        if switched_to_sequential {
            return;
        }
        if let Some(err) = last_err {
            let mut st = shared.lock_state();
            st.in_flight.remove(&block_idx);
            if st.blocks.get(&block_idx).is_some_and(|b| !b.complete) {
                st.blocks.remove(&block_idx);
            }
            if last_status == Some(403) || st.cursor_block == block_idx {
                warn!("stream_buffer[{worker_id}]: {err}");
                st.error = Some(err);
            } else {
                debug!("stream_buffer[{worker_id}]: non-cursor prefetch failed: {err}");
            }
            shared.data_cv.notify_all();
            shared.work_cv.notify_all();
        }
    }
}

impl Read for ParallelStreamBuffer {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let (block_idx, off_in_block) = offset_to_block(self.pos);
        {
            let mut st = self.shared.lock_state();
            st.cursor_offset = self.pos;
            if st.cursor_block != block_idx {
                st.cursor_block = block_idx;
                self.shared.seek_epoch.fetch_add(1, Ordering::Release);
            }
            self.shared.work_cv.notify_all();

            loop {
                if let Some(total) = st.total_len
                    && self.pos >= total
                {
                    return Ok(0);
                }
                if let Some(block) = st.blocks.get(&block_idx) {
                    if off_in_block < block.bytes.len() {
                        let avail = &block.bytes[off_in_block..];
                        let n = avail.len().min(buf.len());
                        buf[..n].copy_from_slice(&avail[..n]);
                        self.pos = self.pos.saturating_add(n as u64);
                        let (next_blk, _) = offset_to_block(self.pos);
                        st.cursor_offset = self.pos;
                        if next_blk != st.cursor_block {
                            st.cursor_block = next_blk;
                            self.shared.work_cv.notify_all();
                        }
                        return Ok(n);
                    }
                    if block.complete {
                        // Block ended shorter than expected -> EOF.
                        return Ok(0);
                    }
                }
                if let Some(ref err) = st.error {
                    return Err(io::Error::other(err.clone()));
                }
                if st.closed {
                    return Ok(0);
                }
                st = self
                    .shared
                    .data_cv
                    .wait_timeout(st, Duration::from_millis(250))
                    .unwrap_or_else(|p| p.into_inner())
                    .0;
            }
        }
    }
}

impl Seek for ParallelStreamBuffer {
    fn seek(&mut self, style: SeekFrom) -> io::Result<u64> {
        let total = self.shared.lock_state().total_len;
        let next = match style {
            SeekFrom::Start(n) => n,
            SeekFrom::Current(delta) => {
                if delta >= 0 {
                    self.pos.saturating_add(delta as u64)
                } else {
                    self.pos.saturating_sub(delta.unsigned_abs())
                }
            }
            SeekFrom::End(delta) => {
                let len = total.ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::Unsupported,
                        "cannot seek from end when stream length is unknown",
                    )
                })?;
                if delta >= 0 {
                    len.saturating_add(delta as u64)
                } else {
                    len.saturating_sub(delta.unsigned_abs())
                }
            }
        };
        let clamped = total.map_or(next, |len| next.min(len));
        self.retarget(clamped);
        Ok(clamped)
    }
}

impl MediaSource for ParallelStreamBuffer {
    fn is_seekable(&self) -> bool {
        let st = self.shared.lock_state();
        st.range_supported || st.total_len.is_some()
    }

    fn byte_len(&self) -> Option<u64> {
        self.shared.lock_state().total_len
    }
}

/// Virtual stream splicing an in-memory fMP4 init segment (`ftyp + moov`) ahead of a ranged
/// [`ParallelStreamBuffer`] starting at `base_offset` (for O(1) `sidx` fragment seeking).
pub struct SplicedFmp4Source {
    init_bytes: Arc<[u8]>,
    buffer: ParallelStreamBuffer,
    base_offset: u64,
    pos: u64,
}

impl SplicedFmp4Source {
    pub fn new(init_bytes: Arc<[u8]>, mut buffer: ParallelStreamBuffer, base_offset: u64) -> Self {
        buffer.retarget(base_offset);
        Self {
            init_bytes,
            buffer,
            base_offset,
            pos: 0,
        }
    }

    #[allow(dead_code)]
    pub fn hit_http_403(&self) -> bool {
        self.buffer.hit_http_403()
    }

    #[allow(dead_code)]
    pub fn last_error(&self) -> Option<String> {
        self.buffer.last_error()
    }
}

impl Read for SplicedFmp4Source {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let init_len = self.init_bytes.len() as u64;
        if self.pos < init_len {
            let off = self.pos as usize;
            let n = (self.init_bytes.len() - off).min(buf.len());
            buf[..n].copy_from_slice(&self.init_bytes[off..off + n]);
            self.pos += n as u64;
            return Ok(n);
        }
        let target = self.base_offset.saturating_add(self.pos - init_len);
        if self.buffer.pos != target {
            self.buffer.retarget(target);
        }
        let n = self.buffer.read(buf)?;
        self.pos = self.pos.saturating_add(n as u64);
        Ok(n)
    }
}

impl Seek for SplicedFmp4Source {
    fn seek(&mut self, style: SeekFrom) -> io::Result<u64> {
        let virtual_len = self.byte_len();
        let next = match style {
            SeekFrom::Start(n) => n,
            SeekFrom::Current(d) => {
                if d >= 0 {
                    self.pos.saturating_add(d as u64)
                } else {
                    self.pos.saturating_sub(d.unsigned_abs())
                }
            }
            SeekFrom::End(d) => {
                let len = virtual_len.ok_or_else(|| {
                    io::Error::new(io::ErrorKind::Unsupported, "unknown spliced length")
                })?;
                if d >= 0 {
                    len.saturating_add(d as u64)
                } else {
                    len.saturating_sub(d.unsigned_abs())
                }
            }
        };
        self.pos = virtual_len.map_or(next, |l| next.min(l));
        let init_len = self.init_bytes.len() as u64;
        if self.pos >= init_len {
            self.buffer
                .retarget(self.base_offset.saturating_add(self.pos - init_len));
        }
        Ok(self.pos)
    }
}

impl MediaSource for SplicedFmp4Source {
    fn is_seekable(&self) -> bool {
        // Non-seekable so Symphonia `IsoMp4Reader` reads only `init_bytes` (`ftyp + moov`)
        // during probe instead of linearly scanning every `moof`/`mdat` of a 1-hour stream.
        // Seeking is performed in O(1) by `engine.rs` via the `sidx` index.
        false
    }

    fn byte_len(&self) -> Option<u64> {
        None
    }
}

// ---------------------------------------------------------------------------- HLS `.m3u8` / DASH Segments

/// Describes a single HLS or DASH media segment.
#[derive(Clone, Debug, PartialEq)]
pub struct MediaSegment {
    pub url: String,
    /// Optional inclusive `(from, to)` byte range.
    pub byte_range: Option<(u64, u64)>,
    pub start_secs: f64,
    pub duration_secs: f64,
}

/// Parsed HLS playlist (either master variant pointer or media segment list).
#[derive(Clone, Debug, PartialEq)]
pub enum HlsPlaylist {
    Master {
        audio_url: String,
    },
    Media {
        init_url: Option<(String, Option<(u64, u64)>)>,
        segments: Vec<MediaSegment>,
    },
}

fn resolve_url(base: &str, relative: &str) -> String {
    if let Ok(base_url) = Url::parse(base)
        && let Ok(joined) = base_url.join(relative.trim())
    {
        return joined.to_string();
    }
    relative.trim().to_string()
}

fn parse_attr_quoted(line: &str, key: &str) -> Option<String> {
    let needle = format!("{key}=\"");
    let (_, rest) = line.split_once(&needle)?;
    let (val, _) = rest.split_once('"')?;
    Some(val.to_string())
}

fn parse_attr_num(line: &str, key: &str) -> Option<u64> {
    let needle = format!("{key}=");
    let (_, rest) = line.split_once(&needle)?;
    let token = rest.split([',', ' ', '\r', '\n']).next()?;
    token.trim().parse::<u64>().ok()
}

fn parse_byterange(spec: &str, prev_end: Option<u64>) -> Option<(u64, u64)> {
    let trimmed = spec.trim();
    if let Some((len_s, off_s)) = trimmed.split_once('@') {
        let len = len_s.trim().parse::<u64>().ok()?;
        let off = off_s.trim().parse::<u64>().ok()?;
        if len == 0 {
            return None;
        }
        Some((off, off.saturating_add(len - 1)))
    } else {
        let len = trimmed.parse::<u64>().ok()?;
        let off = prev_end.map_or(0, |e| e.saturating_add(1));
        if len == 0 {
            return None;
        }
        Some((off, off.saturating_add(len - 1)))
    }
}

/// Parses an HLS `.m3u8` master or media playlist into audio variant URL or segment list.
pub fn parse_hls_playlist(manifest_url: &str, text: &str) -> Option<HlsPlaylist> {
    if text.contains("#EXT-X-STREAM-INF") || text.contains("#EXT-X-MEDIA:") {
        // Prefer audio-only rendition if advertised.
        for line in text.lines() {
            let t = line.trim();
            if t.starts_with("#EXT-X-MEDIA:")
                && t.contains("TYPE=AUDIO")
                && let Some(uri) = parse_attr_quoted(t, "URI")
            {
                return Some(HlsPlaylist::Master {
                    audio_url: resolve_url(manifest_url, &uri),
                });
            }
        }
        // Fallback: pick highest bandwidth variant URL.
        let mut best: Option<(u64, String)> = None;
        let mut pending_bw: Option<u64> = None;
        for line in text.lines() {
            let t = line.trim();
            if t.is_empty() {
                continue;
            }
            if t.starts_with("#EXT-X-STREAM-INF:") {
                pending_bw = Some(parse_attr_num(t, "BANDWIDTH").unwrap_or(0));
            } else if !t.starts_with('#')
                && let Some(bw) = pending_bw.take()
            {
                let candidate = resolve_url(manifest_url, t);
                if best.as_ref().is_none_or(|(b, _)| bw >= *b) {
                    best = Some((bw, candidate));
                }
            }
        }
        if let Some((_, audio_url)) = best {
            return Some(HlsPlaylist::Master { audio_url });
        }
    }

    let mut init_url: Option<(String, Option<(u64, u64)>)> = None;
    let mut segments = Vec::new();
    let mut pending_dur: Option<f64> = None;
    let mut pending_range: Option<(u64, u64)> = None;
    let mut last_range_end: Option<u64> = None;
    let mut elapsed_secs = 0.0f64;

    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if let Some(rest) = t.strip_prefix("#EXT-X-MAP:") {
            if let Some(uri) = parse_attr_quoted(rest, "URI") {
                let range =
                    parse_attr_quoted(rest, "BYTERANGE").and_then(|s| parse_byterange(&s, None));
                init_url = Some((resolve_url(manifest_url, &uri), range));
            }
        } else if let Some(rest) = t.strip_prefix("#EXTINF:") {
            let dur_str = rest.split(',').next().unwrap_or("0");
            pending_dur = dur_str.trim().parse::<f64>().ok().filter(|d| *d >= 0.0);
        } else if let Some(rest) = t.strip_prefix("#EXT-X-BYTERANGE:") {
            pending_range = parse_byterange(rest, last_range_end);
            if let Some((_, end)) = pending_range {
                last_range_end = Some(end);
            }
        } else if !t.starts_with('#') {
            let dur = pending_dur.take().unwrap_or(0.0);
            let range = pending_range.take();
            segments.push(MediaSegment {
                url: resolve_url(manifest_url, t),
                byte_range: range,
                start_secs: elapsed_secs,
                duration_secs: dur,
            });
            elapsed_secs += dur;
        }
    }

    (!segments.is_empty()).then_some(HlsPlaylist::Media { init_url, segments })
}

/// Extracts elementary audio PES payload bytes (ADTS AAC / MP3) from MPEG-TS packets.
/// Non-TS input is returned unchanged.
pub fn demux_mpegts_audio(data: &[u8]) -> Vec<u8> {
    if data.len() < 188 || data[0] != 0x47 {
        return data.to_vec();
    }
    if data.len() >= 376 && data[188] != 0x47 {
        return data.to_vec();
    }
    let mut audio_pid: Option<u16> = None;
    let mut pmt_pid: Option<u16> = None;
    let mut out = Vec::with_capacity(data.len() / 2);

    for pkt in data.chunks_exact(188) {
        if pkt[0] != 0x47 {
            continue;
        }
        let pusi = (pkt[1] & 0x40) != 0;
        let pid = ((u16::from(pkt[1]) & 0x1F) << 8) | u16::from(pkt[2]);
        let afc = (pkt[3] >> 4) & 0x03;
        if afc == 0 || afc == 2 {
            continue;
        }
        let mut off = 4usize;
        if afc == 3 {
            let af_len = usize::from(*pkt.get(4).unwrap_or(&0));
            off = off.saturating_add(1 + af_len);
        }
        let Some(payload) = pkt.get(off..) else {
            continue;
        };
        if payload.is_empty() {
            continue;
        }

        // PAT -> locate PMT PID
        if pid == 0 && pusi {
            let ptr = usize::from(payload[0]);
            if let Some(sec) = payload.get(1 + ptr..)
                && sec.len() >= 12
                && sec[0] == 0x00
            {
                let prog_pid = ((u16::from(sec[10]) & 0x1F) << 8) | u16::from(sec[11]);
                if prog_pid != 0 {
                    pmt_pid = Some(prog_pid);
                }
            }
            continue;
        }
        // PMT -> locate audio elementary PID (AAC ADTS 0x0F, LATM 0x11, MP3 0x03/0x04)
        if pmt_pid == Some(pid) && pusi {
            let ptr = usize::from(payload[0]);
            if let Some(sec) = payload.get(1 + ptr..)
                && sec.len() >= 12
                && sec[0] == 0x02
            {
                let sec_len = ((usize::from(sec[1]) & 0x0F) << 8) | usize::from(sec[2]);
                let info_len = ((usize::from(sec[10]) & 0x0F) << 8) | usize::from(sec[11]);
                let end = (3 + sec_len).saturating_sub(4).min(sec.len());
                let mut i = (12 + info_len).min(end);
                while i + 5 <= end {
                    let stype = sec[i];
                    let epid = ((u16::from(sec[i + 1]) & 0x1F) << 8) | u16::from(sec[i + 2]);
                    let es_info = ((usize::from(sec[i + 3]) & 0x0F) << 8) | usize::from(sec[i + 4]);
                    if matches!(stype, 0x03 | 0x04 | 0x0F | 0x11) {
                        audio_pid = Some(epid);
                        break;
                    }
                    i += 5 + es_info;
                }
            }
            continue;
        }

        if let Some(target_pid) = audio_pid {
            if pid != target_pid {
                continue;
            }
        }
        if pusi && payload.len() >= 9 && payload[0] == 0 && payload[1] == 0 && payload[2] == 1 {
            let stream_id = payload[3];
            if (0xC0..=0xDF).contains(&stream_id) {
                audio_pid = Some(pid);
                let pes_hdr_len = usize::from(payload[8]);
                if let Some(es) = payload.get(9 + pes_hdr_len..) {
                    out.extend_from_slice(es);
                }
            }
        } else if audio_pid == Some(pid) {
            out.extend_from_slice(payload);
        }
    }

    if out.is_empty() { data.to_vec() } else { out }
}

struct SegState {
    segments: Vec<MediaSegment>,
    user_agent: String,
    cursor_seg: usize,
    cached: HashMap<usize, Vec<u8>>,
    in_flight: HashSet<usize>,
    error: Option<String>,
    closed: bool,
}

struct SegShared {
    state: Mutex<SegState>,
    work_cv: Condvar,
    data_cv: Condvar,
}

impl SegShared {
    fn lock_state(&self) -> std::sync::MutexGuard<'_, SegState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// 4-worker parallel HLS `.m3u8` / DASH segment reader implementing `Read + Seek + MediaSource`.
pub struct SegmentedStreamSource {
    shared: Arc<SegShared>,
    init_bytes: Vec<u8>,
    segments_meta: Vec<MediaSegment>,
    cur_seg: usize,
    in_init: bool,
    seg_off: usize,
    workers: Vec<thread::JoinHandle<()>>,
}

impl SegmentedStreamSource {
    /// Fetches an HLS `.m3u8` playlist (resolving master playlists once) and starts 4 segment workers.
    pub fn open_hls(
        manifest_url: &str,
        user_agent: &str,
        http: Arc<dyn HttpTransport>,
    ) -> Result<Self, String> {
        let headers = if user_agent.is_empty() {
            Vec::new()
        } else {
            vec![("User-Agent", user_agent)]
        };
        let mut current_url = manifest_url.to_string();
        for _ in 0..2 {
            let resp = http
                .get_bytes(&current_url, &headers)
                .map_err(|e| format!("fetch HLS playlist: {e}"))?;
            if !(200..300).contains(&resp.status) {
                return Err(format!("HLS playlist HTTP {}", resp.status));
            }
            let text = String::from_utf8_lossy(&resp.bytes);
            match parse_hls_playlist(&current_url, &text) {
                Some(HlsPlaylist::Master { audio_url }) => {
                    current_url = audio_url;
                }
                Some(HlsPlaylist::Media { init_url, segments }) => {
                    let init_bytes = if let Some((url, range)) = init_url {
                        fetch_segment_bytes(http.as_ref(), &url, range, user_agent)?
                    } else {
                        Vec::new()
                    };
                    return Ok(Self::from_segments(
                        segments,
                        init_bytes,
                        user_agent.to_string(),
                        http,
                    ));
                }
                None => return Err("empty or unsupported HLS playlist".to_string()),
            }
        }
        Err("HLS master playlist nesting exceeded".to_string())
    }

    /// Creates a parallel reader directly from DASH or pre-parsed HLS segments.
    pub fn from_segments(
        segments: Vec<MediaSegment>,
        init_bytes: Vec<u8>,
        user_agent: String,
        http: Arc<dyn HttpTransport>,
    ) -> Self {
        let segments_meta = segments.clone();
        let shared = Arc::new(SegShared {
            state: Mutex::new(SegState {
                segments,
                user_agent,
                cursor_seg: 0,
                cached: HashMap::new(),
                in_flight: HashSet::new(),
                error: None,
                closed: false,
            }),
            work_cv: Condvar::new(),
            data_cv: Condvar::new(),
        });
        let mut workers = Vec::with_capacity(WORKER_COUNT);
        for id in 0..WORKER_COUNT {
            let sh = Arc::clone(&shared);
            let tr = Arc::clone(&http);
            if let Ok(handle) = thread::Builder::new()
                .name(format!("yourust-segbuf-{id}"))
                .spawn(move || seg_worker_loop(sh, tr))
            {
                workers.push(handle);
            }
        }
        let in_init = !init_bytes.is_empty();
        Self {
            shared,
            init_bytes,
            segments_meta,
            cur_seg: 0,
            in_init,
            seg_off: 0,
            workers,
        }
    }

    /// Total duration across all known segments, if any.
    pub fn total_duration_secs(&self) -> Option<f64> {
        let last = self.segments_meta.last()?;
        let total = last.start_secs + last.duration_secs;
        (total > 0.0).then_some(total)
    }

    /// Jumps all 4 parallel workers immediately to the segment covering `target_secs`.
    /// Returns the chosen segment's start time in seconds.
    pub fn seek_to_time(&mut self, target_secs: f64) -> f64 {
        let idx = self
            .segments_meta
            .partition_point(|s| s.start_secs <= target_secs)
            .saturating_sub(1);
        self.cur_seg = idx;
        self.in_init = !self.init_bytes.is_empty();
        self.seg_off = 0;
        let mut st = self.shared.lock_state();
        st.cursor_seg = idx;
        self.shared.work_cv.notify_all();
        self.segments_meta.get(idx).map_or(0.0, |s| s.start_secs)
    }

    pub fn close(&self) {
        let mut st = self.shared.lock_state();
        st.closed = true;
        self.shared.work_cv.notify_all();
        self.shared.data_cv.notify_all();
    }
}

impl Drop for SegmentedStreamSource {
    fn drop(&mut self) {
        self.close();
        for handle in self.workers.drain(..) {
            let _ = handle.join();
        }
    }
}

fn fetch_segment_bytes(
    http: &dyn HttpTransport,
    url: &str,
    range: Option<(u64, u64)>,
    user_agent: &str,
) -> Result<Vec<u8>, String> {
    let range_hdr = range.map(|(a, b)| format!("bytes={a}-{b}"));
    let mut headers = Vec::with_capacity(2);
    if !user_agent.is_empty() {
        headers.push(("User-Agent", user_agent));
    }
    if let Some(ref rh) = range_hdr {
        headers.push(("Range", rh.as_str()));
    }
    let resp = http
        .get_bytes(url, &headers)
        .map_err(|e| format!("segment fetch error: {e}"))?;
    if !(200..300).contains(&resp.status) {
        return Err(format!("segment HTTP {}", resp.status));
    }
    Ok(resp.bytes)
}

fn seg_worker_loop(shared: Arc<SegShared>, http: Arc<dyn HttpTransport>) {
    loop {
        let (idx, seg, ua) = {
            let mut st = shared.lock_state();
            loop {
                if st.closed || st.error.is_some() {
                    return;
                }
                let end = st
                    .cursor_seg
                    .saturating_add(SEGMENT_PREFETCH_WINDOW)
                    .min(st.segments.len());
                let mut picked = None;
                for i in st.cursor_seg..end {
                    if !st.cached.contains_key(&i) && !st.in_flight.contains(&i) {
                        st.in_flight.insert(i);
                        picked = Some((i, st.segments[i].clone(), st.user_agent.clone()));
                        break;
                    }
                }
                if let Some(task) = picked {
                    break task;
                }
                st = shared.work_cv.wait(st).unwrap_or_else(|p| p.into_inner());
            }
        };

        let mut data = None;
        let mut last_err = None;
        for attempt in 0..MAX_BLOCK_RETRIES {
            match fetch_segment_bytes(http.as_ref(), &seg.url, seg.byte_range, &ua) {
                Ok(raw) => {
                    data = Some(demux_mpegts_audio(&raw));
                    break;
                }
                Err(e) => {
                    last_err = Some(e);
                    if attempt + 1 < MAX_BLOCK_RETRIES {
                        thread::sleep(Duration::from_millis(80 * u64::from(attempt + 1)));
                    }
                }
            }
        }

        let mut st = shared.lock_state();
        st.in_flight.remove(&idx);
        if let Some(bytes) = data {
            st.cached.insert(idx, bytes);
            if st.cached.len() > MAX_RESIDENT_SEGMENTS {
                let cursor = st.cursor_seg;
                while st.cached.len() > MAX_RESIDENT_SEGMENTS {
                    let victim = st
                        .cached
                        .keys()
                        .copied()
                        .filter(|&k| k != cursor)
                        .max_by_key(|&k| k.abs_diff(cursor));
                    if let Some(v) = victim {
                        st.cached.remove(&v);
                    } else {
                        break;
                    }
                }
            }
        } else if let Some(err) = last_err
            && idx == st.cursor_seg
        {
            st.error = Some(err);
        }
        shared.data_cv.notify_all();
        shared.work_cv.notify_all();
    }
}

impl Read for SegmentedStreamSource {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.in_init {
            let avail = &self.init_bytes[self.seg_off..];
            let n = avail.len().min(buf.len());
            buf[..n].copy_from_slice(&avail[..n]);
            self.seg_off += n;
            if self.seg_off >= self.init_bytes.len() {
                self.in_init = false;
                self.seg_off = 0;
            }
            return Ok(n);
        }

        let mut st = self.shared.lock_state();
        loop {
            if self.cur_seg >= st.segments.len() {
                return Ok(0);
            }
            st.cursor_seg = self.cur_seg;
            self.shared.work_cv.notify_all();
            if let Some(seg_bytes) = st.cached.get(&self.cur_seg) {
                if self.seg_off < seg_bytes.len() {
                    let avail = &seg_bytes[self.seg_off..];
                    let n = avail.len().min(buf.len());
                    buf[..n].copy_from_slice(&avail[..n]);
                    self.seg_off += n;
                    if self.seg_off >= seg_bytes.len() {
                        self.cur_seg += 1;
                        self.seg_off = 0;
                        st.cursor_seg = self.cur_seg;
                        self.shared.work_cv.notify_all();
                    }
                    return Ok(n);
                }
                self.cur_seg += 1;
                self.seg_off = 0;
                continue;
            }
            if let Some(ref err) = st.error {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, err.clone()));
            }
            if st.closed {
                return Ok(0);
            }
            st = self
                .shared
                .data_cv
                .wait_timeout(st, Duration::from_millis(250))
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
    }
}

impl Seek for SegmentedStreamSource {
    fn seek(&mut self, style: SeekFrom) -> io::Result<u64> {
        // Logical byte seeking is used by format probes within the initial buffer.
        if style == SeekFrom::Start(0) {
            self.in_init = !self.init_bytes.is_empty();
            self.seg_off = 0;
            return Ok(0);
        }
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "use seek_to_time for HLS/DASH segment seeking",
        ))
    }
}

impl MediaSource for SegmentedStreamSource {
    fn is_seekable(&self) -> bool {
        false
    }

    fn byte_len(&self) -> Option<u64> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::atomic::AtomicUsize;
    use yourust_source::{HttpBytesResponse, HttpResponse, SourceError};

    /// Minimal HTTP/1.1 loopback transport using `std::net::TcpStream` (no external deps, 100% offline).
    struct LoopbackHttp;

    impl HttpTransport for LoopbackHttp {
        fn post_json(
            &self,
            _url: &str,
            _headers: &[(&str, &str)],
            _body: &str,
        ) -> Result<HttpResponse, SourceError> {
            Err(SourceError::Http("unused".into()))
        }

        fn get_bytes(
            &self,
            url: &str,
            headers: &[(&str, &str)],
        ) -> Result<HttpBytesResponse, SourceError> {
            let mut body = Vec::new();
            let meta = self.stream_bytes_with_meta(url, headers, &mut |_| true, &mut |chunk| {
                body.extend_from_slice(chunk);
                true
            })?;
            Ok(HttpBytesResponse {
                status: meta.status,
                bytes: body,
            })
        }

        fn stream_bytes_with_meta(
            &self,
            url: &str,
            headers: &[(&str, &str)],
            on_meta: &mut dyn FnMut(&HttpStreamMeta) -> bool,
            on_chunk: &mut dyn FnMut(&[u8]) -> bool,
        ) -> Result<HttpStreamMeta, SourceError> {
            let rest = url
                .strip_prefix("http://")
                .ok_or_else(|| SourceError::Http("expected http://".into()))?;
            let (addr, path) = rest.split_once('/').unwrap_or((rest, ""));
            let mut stream =
                std::net::TcpStream::connect(addr).map_err(|e| SourceError::Http(e.to_string()))?;
            let mut req = format!("GET /{path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
            for (k, v) in headers {
                req.push_str(&format!("{k}: {v}\r\n"));
            }
            req.push_str("\r\n");
            stream
                .write_all(req.as_bytes())
                .map_err(|e| SourceError::Http(e.to_string()))?;

            let mut raw = Vec::new();
            let mut buf = [0u8; 8192];
            let header_end = loop {
                let n = stream
                    .read(&mut buf)
                    .map_err(|e| SourceError::Http(e.to_string()))?;
                if n == 0 {
                    return Err(SourceError::Http("unexpected EOF in headers".into()));
                }
                raw.extend_from_slice(&buf[..n]);
                if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos;
                }
            };
            let hdr_text = String::from_utf8_lossy(&raw[..header_end]);
            let mut lines = hdr_text.lines();
            let status_line = lines.next().unwrap_or("");
            let status = status_line
                .split_whitespace()
                .nth(1)
                .and_then(|s| s.parse::<u16>().ok())
                .unwrap_or(500);
            let mut meta = HttpStreamMeta {
                status,
                ..Default::default()
            };
            for line in lines {
                if let Some((k, v)) = line.split_once(':') {
                    let kl = k.trim().to_ascii_lowercase();
                    let vt = v.trim();
                    if kl == "content-length" {
                        meta.content_length = vt.parse::<u64>().ok();
                    } else if kl == "content-range" {
                        meta.content_range_total = yourust_source::parse_content_range_total(vt);
                    } else if kl == "accept-ranges" && vt.eq_ignore_ascii_case("bytes") {
                        meta.accept_ranges = true;
                    }
                }
            }
            if !(200..300).contains(&status) || !on_meta(&meta) {
                return Ok(meta);
            }
            let body_start = header_end + 4;
            if body_start < raw.len() && !on_chunk(&raw[body_start..]) {
                return Ok(meta);
            }
            loop {
                let n = stream
                    .read(&mut buf)
                    .map_err(|e| SourceError::Http(e.to_string()))?;
                if n == 0 {
                    break;
                }
                if !on_chunk(&buf[..n]) {
                    break;
                }
            }
            Ok(meta)
        }
    }

    fn spawn_loopback_range_server(
        data: Arc<Vec<u8>>,
        delay_ms: u64,
    ) -> (
        String,
        Arc<AtomicUsize>,
        Arc<Mutex<Vec<(u64, u64)>>>,
        Arc<AtomicBool>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let _ = listener.set_nonblocking(true);
        let peak_conc = Arc::new(AtomicUsize::new(0));
        let cur_conc = Arc::new(AtomicUsize::new(0));
        let seen_ranges = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));

        let peak_c = Arc::clone(&peak_conc);
        let cur_c = Arc::clone(&cur_conc);
        let ranges_c = Arc::clone(&seen_ranges);
        let stop_c = Arc::clone(&stop);

        thread::spawn(move || {
            while !stop_c.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut sock, _)) => {
                        let d = Arc::clone(&data);
                        let p = Arc::clone(&peak_c);
                        let c = Arc::clone(&cur_c);
                        let r = Arc::clone(&ranges_c);
                        thread::spawn(move || {
                            let active = c.fetch_add(1, Ordering::SeqCst) + 1;
                            p.fetch_max(active, Ordering::SeqCst);
                            let mut buf = [0u8; 4096];
                            let n = sock.read(&mut buf).unwrap_or(0);
                            let req = String::from_utf8_lossy(&buf[..n]);
                            let first = req.lines().next().unwrap_or("");
                            let path = first.split_whitespace().nth(1).unwrap_or("/");
                            let mut range_req: Option<(u64, u64)> = None;
                            let mut is_query = false;

                            if let Some(q) = url_param(path, "range")
                                && let Some((a, b)) = q.split_once('-')
                                && let (Ok(from), Ok(to)) = (a.parse::<u64>(), b.parse::<u64>())
                            {
                                range_req = Some((from, to));
                                is_query = true;
                            } else {
                                for line in req.lines() {
                                    if let Some((k, v)) = line.split_once(':')
                                        && k.trim().eq_ignore_ascii_case("range")
                                        && let Some(spec) = v.trim().strip_prefix("bytes=")
                                        && let Some((a, b)) = spec.split_once('-')
                                        && let (Ok(from), Ok(to)) =
                                            (a.parse::<u64>(), b.parse::<u64>())
                                    {
                                        range_req = Some((from, to));
                                    }
                                }
                            }

                            if delay_ms > 0 {
                                thread::sleep(Duration::from_millis(delay_ms));
                            }

                            if let Some((from, to)) = range_req {
                                r.lock().unwrap().push((from, to));
                                let total = d.len() as u64;
                                if from >= total {
                                    let _ = write!(
                                        sock,
                                        "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\n\r\n"
                                    );
                                } else {
                                    let end = to.min(total - 1);
                                    let slice = &d[from as usize..=end as usize];
                                    if is_query {
                                        let _ = write!(
                                            sock,
                                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                                            slice.len()
                                        );
                                    } else {
                                        let _ = write!(
                                            sock,
                                            "HTTP/1.1 206 Partial Content\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {from}-{end}/{total}\r\nContent-Length: {}\r\n\r\n",
                                            slice.len()
                                        );
                                    }
                                    let _ = sock.write_all(slice);
                                }
                            } else {
                                let _ = write!(
                                    sock,
                                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                                    d.len()
                                );
                                let _ = sock.write_all(&d);
                            }
                            c.fetch_sub(1, Ordering::SeqCst);
                        });
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        (
            format!("http://{addr}/track.bin"),
            peak_conc,
            seen_ranges,
            stop,
        )
    }

    #[test]
    fn block_geometry_uses_64k_first_and_256k_subsequent_blocks() {
        assert_eq!(offset_to_block(0), (0, 0));
        assert_eq!(offset_to_block(65_535), (0, 65_535));
        assert_eq!(offset_to_block(65_536), (1, 0));
        assert_eq!(offset_to_block(65_536 + 262_144), (2, 0));
        assert_eq!(block_range(0, Some(700_000)), Some((0, 65_535)));
        assert_eq!(block_range(1, Some(700_000)), Some((65_536, 327_679)));
        assert_eq!(block_range(2, Some(700_000)), Some((327_680, 589_823)));
        assert_eq!(block_range(3, Some(700_000)), Some((589_824, 699_999)));
        assert_eq!(block_range(4, Some(700_000)), None);
    }

    #[test]
    fn range_mode_auto_detects_youtube_vs_standard_http() {
        assert_eq!(
            RangeMode::Auto
                .resolve_for_url("https://rr1---sn-a.googlevideo.com/videoplayback?itag=140"),
            RangeMode::QueryParam
        );
        assert_eq!(
            RangeMode::Auto.resolve_for_url("https://cf-media.sndcdn.com/audio.mp3"),
            RangeMode::HttpHeader
        );
    }

    #[test]
    fn parallel_http_header_range_fetches_concurrently_with_exact_bytes() {
        let data: Vec<u8> = (0..700_000u32)
            .map(|i| (i.wrapping_mul(31) & 0xFF) as u8)
            .collect();
        let data_arc = Arc::new(data.clone());
        let (url, peak_conc, seen, stop) = spawn_loopback_range_server(data_arc, 25);

        let mut reader = ParallelStreamBuffer::open(
            url,
            "YouRust-Test".into(),
            RangeMode::HttpHeader,
            None,
            Arc::new(LoopbackHttp),
        );
        let mut out = Vec::new();
        reader
            .read_to_end(&mut out)
            .expect("read full ranged stream");
        stop.store(true, Ordering::Relaxed);

        assert_eq!(out, data);
        assert!(
            peak_conc.load(Ordering::SeqCst) >= 2,
            "expected parallel workers >= 2, got {}",
            peak_conc.load(Ordering::SeqCst)
        );
        let ranges = seen.lock().unwrap();
        assert!(
            ranges.iter().any(|&(a, b)| a == 0 && b == 65_535),
            "expected 64 KB first block, saw {ranges:?}"
        );
    }

    #[test]
    fn parallel_query_range_mode_works_like_youtube() {
        let data: Vec<u8> = (0..400_000u32).map(|i| (i ^ (i >> 8)) as u8).collect();
        let (base_url, _peak, seen, stop) = spawn_loopback_range_server(Arc::new(data.clone()), 5);
        let url = format!("{base_url}?itag=140&clen={}", data.len());

        let mut reader = ParallelStreamBuffer::open(
            url,
            "YouRust-Test".into(),
            RangeMode::QueryParam,
            None,
            Arc::new(LoopbackHttp),
        );
        let mut out = Vec::new();
        reader
            .read_to_end(&mut out)
            .expect("read query-range stream");
        stop.store(true, Ordering::Relaxed);

        assert_eq!(out, data);
        assert!(
            seen.lock()
                .unwrap()
                .iter()
                .any(|&(a, b)| a == 0 && b == 65_535)
        );
    }

    #[test]
    fn seek_jumps_directly_to_target_block_without_fetching_middle() {
        let total = 3 * 1024 * 1024usize; // 3 MiB
        let data: Vec<u8> = (0..total)
            .map(|i| (i.wrapping_mul(17) & 0xFF) as u8)
            .collect();
        let (url, _peak, seen, stop) = spawn_loopback_range_server(Arc::new(data.clone()), 10);

        let mut reader = ParallelStreamBuffer::open(
            url,
            "YouRust-Test".into(),
            RangeMode::HttpHeader,
            Some(total as u64),
            Arc::new(LoopbackHttp),
        );
        let target = 2 * 1024 * 1024u64;
        let seeked = reader.seek(SeekFrom::Start(target)).expect("seek to 2 MiB");
        assert_eq!(seeked, target);
        let mut slice = vec![0u8; 4096];
        reader.read_exact(&mut slice).expect("read after seek");
        stop.store(true, Ordering::Relaxed);

        assert_eq!(slice, data[target as usize..target as usize + 4096]);
        let (target_blk, _) = offset_to_block(target);
        let (target_from, _) = block_range(target_blk, Some(total as u64)).unwrap();
        let fetched = seen.lock().unwrap();
        assert!(
            fetched.iter().any(|&(a, _)| a == target_from),
            "expected target block {target_blk} (offset {target_from}) to be fetched, saw {fetched:?}"
        );
    }

    #[test]
    fn parses_hls_playlist_and_streams_segments_with_seek() {
        let seg0 = b"SEG0_AUDIO_PAYLOAD_12345".to_vec();
        let seg1 = b"SEG1_AUDIO_PAYLOAD_67890".to_vec();
        let seg2 = b"SEG2_AUDIO_PAYLOAD_ABCDE".to_vec();
        let m3u8 = "#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXTINF:4.0,\nseg0.aac\n#EXTINF:4.0,\nseg1.aac\n#EXTINF:4.0,\nseg2.aac\n#EXT-X-ENDLIST\n";
        let parsed = parse_hls_playlist("https://cdn.example/live/index.m3u8", m3u8)
            .expect("parse media playlist");
        let HlsPlaylist::Media { segments, .. } = parsed else {
            panic!("expected media playlist");
        };
        assert_eq!(segments.len(), 3);
        assert_eq!(segments[1].url, "https://cdn.example/live/seg1.aac");
        assert!((segments[2].start_secs - 8.0).abs() < 1e-6);

        struct MockSegHttp {
            s0: Vec<u8>,
            s1: Vec<u8>,
            s2: Vec<u8>,
        }
        impl HttpTransport for MockSegHttp {
            fn post_json(
                &self,
                _: &str,
                _: &[(&str, &str)],
                _: &str,
            ) -> Result<HttpResponse, SourceError> {
                Err(SourceError::Http("unused".into()))
            }
            fn get_bytes(
                &self,
                url: &str,
                _: &[(&str, &str)],
            ) -> Result<HttpBytesResponse, SourceError> {
                let bytes = if url.ends_with("seg0.aac") {
                    self.s0.clone()
                } else if url.ends_with("seg1.aac") {
                    self.s1.clone()
                } else {
                    self.s2.clone()
                };
                Ok(HttpBytesResponse { status: 200, bytes })
            }
        }

        let mut src = SegmentedStreamSource::from_segments(
            segments,
            Vec::new(),
            String::new(),
            Arc::new(MockSegHttp {
                s0: seg0.clone(),
                s1: seg1.clone(),
                s2: seg2.clone(),
            }),
        );
        let jumped = src.seek_to_time(8.5);
        assert!((jumped - 8.0).abs() < 1e-6);
        let mut out = Vec::new();
        src.read_to_end(&mut out).expect("read from segment 2");
        assert_eq!(out, seg2);
    }

    #[test]
    fn open_at_starts_at_target_block_without_fetching_block_zero() {
        let total = 2 * 1024 * 1024usize;
        let data: Vec<u8> = (0..total)
            .map(|i| (i.wrapping_mul(13) & 0xFF) as u8)
            .collect();
        let (url, _peak, seen, stop) = spawn_loopback_range_server(Arc::new(data.clone()), 5);

        let start_off = 1024 * 1024u64;
        let mut reader = ParallelStreamBuffer::open_at(
            url,
            "YouRust-Test".into(),
            RangeMode::HttpHeader,
            Some(total as u64),
            start_off,
            Arc::new(LoopbackHttp),
        );
        let mut slice = vec![0u8; 4096];
        reader.read_exact(&mut slice).expect("read from start_off");
        stop.store(true, Ordering::Relaxed);

        assert_eq!(slice, data[start_off as usize..start_off as usize + 4096]);
        let ranges = seen.lock().unwrap();
        assert!(
            !ranges.iter().any(|&(a, _)| a == 0),
            "open_at must not fetch block 0, saw {ranges:?}"
        );
    }

    #[test]
    fn spliced_fmp4_source_is_non_seekable_for_symphonia_probe() {
        struct DummyHttp;
        impl HttpTransport for DummyHttp {
            fn post_json(
                &self,
                _: &str,
                _: &[(&str, &str)],
                _: &str,
            ) -> Result<HttpResponse, SourceError> {
                Err(SourceError::Http("unused".into()))
            }
            fn get_bytes(
                &self,
                _: &str,
                _: &[(&str, &str)],
            ) -> Result<HttpBytesResponse, SourceError> {
                Err(SourceError::Http("unused".into()))
            }
            fn stream_bytes_with_meta(
                &self,
                _: &str,
                _: &[(&str, &str)],
                _: &mut dyn FnMut(&HttpStreamMeta) -> bool,
                _: &mut dyn FnMut(&[u8]) -> bool,
            ) -> Result<HttpStreamMeta, SourceError> {
                Ok(HttpStreamMeta {
                    status: 403,
                    ..Default::default()
                })
            }
        }

        let buf = ParallelStreamBuffer::open_at(
            "http://127.0.0.1:9/videoplayback?itag=140".into(),
            "YouRust-Test".into(),
            RangeMode::QueryParam,
            Some(60 * 1024 * 1024),
            1024,
            Arc::new(DummyHttp),
        );
        let spliced = SplicedFmp4Source::new(Arc::from(&b"ftyp"[..]), buf, 1024);
        assert!(!spliced.is_seekable());
        assert_eq!(spliced.byte_len(), None);
    }

    #[test]
    fn http_403_returns_other_error_not_unexpected_eof() {
        struct ForbiddenHttp;
        impl HttpTransport for ForbiddenHttp {
            fn post_json(
                &self,
                _: &str,
                _: &[(&str, &str)],
                _: &str,
            ) -> Result<HttpResponse, SourceError> {
                Err(SourceError::Http("unused".into()))
            }
            fn get_bytes(
                &self,
                _: &str,
                _: &[(&str, &str)],
            ) -> Result<HttpBytesResponse, SourceError> {
                Err(SourceError::Http("unused".into()))
            }
            fn stream_bytes_with_meta(
                &self,
                _: &str,
                _: &[(&str, &str)],
                on_meta: &mut dyn FnMut(&HttpStreamMeta) -> bool,
                _: &mut dyn FnMut(&[u8]) -> bool,
            ) -> Result<HttpStreamMeta, SourceError> {
                let meta = HttpStreamMeta {
                    status: 403,
                    ..Default::default()
                };
                on_meta(&meta);
                Ok(meta)
            }
        }

        let mut buf = ParallelStreamBuffer::open(
            "http://127.0.0.1:9/forbidden.m4a".into(),
            "YouRust-Test".into(),
            RangeMode::QueryParam,
            None,
            Arc::new(ForbiddenHttp),
        );
        let mut out = [0u8; 64];
        let err = buf.read(&mut out).expect_err("expected HTTP 403 error");
        assert_eq!(err.kind(), io::ErrorKind::Other);
        assert!(err.to_string().contains("403"));
    }
}
