//! Music videos as moving pictures: fragmented MP4 H.264 fetched in byte ranges and
//! decoded via Windows Media Foundation (`mf_h264`) on Windows and `openh264` on Linux/macOS
//! (with automatic cross-fallback on Windows), synced directly to `AudioStatus::position_smooth()`.

use std::collections::{BinaryHeap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

use anyhow::Result;
use egui::{Color32, ColorImage, Pos2, Rect, vec2};
use yourust_source::{DefaultHttpTransport, SourceError};

use crate::audio::AudioStatus;
use crate::innertube::VideoStream;

#[cfg(windows)]
mod mf_h264;
mod openh264_dec;

#[cfg(windows)]
use mf_h264::{DecodedYuvRef, MfH264Decoder};
use openh264_dec::OpenH264Decoder;

/// Frames kept ready: under half a second, bounded memory.
const READY: usize = 12;
/// Decoded this far behind the clock, a frame is skipped without YUV->RGB conversion.
const LATE: f64 = 0.05;
/// The clock this far before what is waiting to show counts as a seek back.
const SEEK_BACK: f64 = 0.5;
/// Maximum unmatched PTS values retained across DPB reordering in `OpenH264`.
const MAX_PENDING_PTS: usize = 16;
const LOOK_EVERY: Duration = Duration::from_millis(250);
const DEFAULT_UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15";

// ---------------------------------------------------------------------------- MP4 / H.264

pub(crate) fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

pub(crate) fn be64(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// Complete ISO-BMFF boxes in `b`: `(fourcc, payload)`.
pub(crate) fn boxes(b: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    let mut at = 0usize;
    std::iter::from_fn(move || {
        let size = be32(b, at)? as usize;
        let body = b.get(at + 8..at + size).filter(|_| size >= 8)?;
        let kind = &b[at + 4..at + 8];
        at += size;
        Some((kind, body))
    })
}

/// First nested ISO-BMFF box along `path`.
pub(crate) fn find<'a>(b: &'a [u8], path: &[&str]) -> Option<&'a [u8]> {
    let (head, rest) = path.split_first()?;
    let body = boxes(b).find(|(kind, _)| *kind == head.as_bytes())?.1;
    if rest.is_empty() {
        Some(body)
    } else {
        find(body, rest)
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Track {
    params: Vec<u8>,
    nal_len: usize,
    timescale: u32,
    default_duration: u32,
    start: i64,
    colors: Colors,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Colors {
    full_range: bool,
    bt601: bool,
}

struct ToRgb {
    black: i32,
    y: i32,
    rv: i32,
    gu: i32,
    gv: i32,
    bu: i32,
}

impl Colors {
    fn to_rgb(self) -> ToRgb {
        let (kr, kb) = if self.bt601 {
            (0.299, 0.114)
        } else {
            (0.2126, 0.0722)
        };
        let kg = 1.0 - kr - kb;
        let (black, y, c) = if self.full_range {
            (0, 1.0, 1.0)
        } else {
            (16, 255.0 / 219.0, 255.0 / 224.0)
        };
        let f = |x: f64| (x * 65536.0).round() as i32;
        ToRgb {
            black,
            y: f(y),
            rv: f(2.0 * (1.0 - kr) * c),
            gu: f(2.0 * (1.0 - kb) * kb / kg * c),
            gv: f(2.0 * (1.0 - kr) * kr / kg * c),
            bu: f(2.0 * (1.0 - kb) * c),
        }
    }
}

impl ToRgb {
    #[inline]
    fn rgb(&self, y: i32, u: u8, v: u8) -> Color32 {
        let (u, v) = (i32::from(u) - 128, i32::from(v) - 128);
        self.luma_chroma(y, self.rv * v, self.gu * u + self.gv * v, self.bu * u)
    }

    #[inline]
    fn luma_chroma(&self, y: i32, rv: i32, guv: i32, bu: i32) -> Color32 {
        let l = (y - self.black) * self.y + 32768;
        let clamp = |x: i32| (x >> 16).clamp(0, 255) as u8;
        Color32::from_rgb(clamp(l + rv), clamp(l - guv), clamp(l + bu))
    }
}

struct Bits<'a> {
    b: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    fn bit(&mut self) -> Option<u32> {
        let byte = *self.b.get(self.at / 8)?;
        let bit = (byte >> (7 - self.at % 8)) & 1;
        self.at += 1;
        Some(u32::from(bit))
    }

    fn bits(&mut self, n: u32) -> Option<u32> {
        (0..n).try_fold(0, |v, _| Some((v << 1) | self.bit()?))
    }

    fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.bit()? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        Some(((1u64 << zeros) - 1 + u64::from(self.bits(zeros)?)).min(u64::from(u32::MAX)) as u32)
    }

    fn se(&mut self) -> Option<i32> {
        let k = i64::from(self.ue()?);
        Some(if k & 1 == 1 { (k + 1) / 2 } else { -(k / 2) } as i32)
    }
}

/// Parses color range and matrix (BT.709 vs BT.601) from an H.264 SPS NAL unit VUI.
fn sps_colors(nal: &[u8]) -> Option<Colors> {
    if nal.first()? & 0x1f != 7 {
        return None;
    }
    let mut rbsp = Vec::with_capacity(nal.len());
    let mut zeros = 0u32;
    for &b in nal.get(1..)? {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        rbsp.push(b);
    }
    let mut r = Bits { b: &rbsp, at: 0 };
    let profile = r.bits(8)?;
    r.bits(16)?;
    r.ue()?;
    if matches!(
        profile,
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135
    ) {
        let chroma = r.ue()?;
        if chroma == 3 {
            r.bit()?;
        }
        r.ue()?;
        r.ue()?;
        r.bit()?;
        if r.bit()? == 1 {
            for i in 0..if chroma == 3 { 12 } else { 8 } {
                if r.bit()? == 1 {
                    let (mut last, mut next) = (8, 8);
                    for _ in 0..if i < 6 { 16 } else { 64 } {
                        if next != 0 {
                            next = (last + r.se()? + 256) % 256;
                        }
                        if next != 0 {
                            last = next;
                        }
                    }
                }
            }
        }
    }
    r.ue()?;
    match r.ue()? {
        0 => {
            r.ue()?;
        }
        1 => {
            r.bit()?;
            r.se()?;
            r.se()?;
            for _ in 0..r.ue()? {
                r.se()?;
            }
        }
        _ => {}
    }
    r.ue()?;
    r.bit()?;
    r.ue()?;
    r.ue()?;
    if r.bit()? == 0 {
        r.bit()?;
    }
    r.bit()?;
    if r.bit()? == 1 {
        for _ in 0..4 {
            r.ue()?;
        }
    }
    if r.bit()? == 0 {
        return Some(Colors::default());
    }
    if r.bit()? == 1 && r.bits(8)? == 255 {
        r.bits(32)?;
    }
    if r.bit()? == 1 {
        r.bit()?;
    }
    if r.bit()? == 0 {
        return Some(Colors::default());
    }
    r.bits(3)?;
    let full_range = r.bit()? == 1;
    let matrix = if r.bit()? == 1 { r.bits(24)? & 0xff } else { 2 };
    Some(Colors {
        full_range,
        bt601: matches!(matrix, 5 | 6),
    })
}

fn parse_track(moov: &[u8]) -> Option<Track> {
    let mdhd = find(moov, &["trak", "mdia", "mdhd"])?;
    let timescale = if mdhd[0] == 1 {
        be32(mdhd, 20)?
    } else {
        be32(mdhd, 12)?
    };
    let stsd = find(moov, &["trak", "mdia", "minf", "stbl", "stsd"])?;
    let at = stsd.windows(4).position(|w| w == b"avcC")? + 4;
    let c = stsd.get(at..)?;
    let nal_len = (*c.get(4)? & 3) as usize + 1;
    let colors = c
        .get(6..8)
        .and_then(|n| c.get(8..8 + u16::from_be_bytes([n[0], n[1]]) as usize))
        .and_then(sps_colors)
        .unwrap_or_default();
    let mut params = Vec::new();
    let mut o = 6usize;
    let mut copy = |count: usize, o: &mut usize| -> Option<()> {
        for _ in 0..count {
            let n = u16::from_be_bytes([*c.get(*o)?, *c.get(*o + 1)?]) as usize;
            params.extend_from_slice(&[0, 0, 0, 1]);
            params.extend_from_slice(c.get(*o + 2..*o + 2 + n)?);
            *o += 2 + n;
        }
        Some(())
    };
    copy((*c.get(5)? & 31) as usize, &mut o)?;
    let pps = *c.get(o)? as usize;
    o += 1;
    copy(pps, &mut o)?;
    let default_duration = find(moov, &["mvex", "trex"])
        .and_then(|t| be32(t, 12))
        .unwrap_or(0);
    let start = find(moov, &["trak", "edts", "elst"])
        .and_then(|e| {
            if e[0] == 1 {
                be64(e, 16).map(|v| v as i64)
            } else {
                be32(e, 12).map(|v| i64::from(v as i32))
            }
        })
        .filter(|v| *v > 0)
        .unwrap_or(0);
    Some(Track {
        params,
        nal_len,
        timescale,
        default_duration,
        start,
        colors,
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Fragment {
    pub(crate) offset: u64,
    pub(crate) size: u32,
    pub(crate) start: f64,
}

pub(crate) fn parse_index(sidx: &[u8], after: u64) -> Option<Vec<Fragment>> {
    let v1 = *sidx.first()? == 1;
    let timescale = be32(sidx, 8)? as f64;
    if timescale <= 0.0 {
        return None;
    }
    let (mut time, first, mut at) = if v1 {
        (be64(sidx, 12)?, be64(sidx, 20)?, 28)
    } else {
        (u64::from(be32(sidx, 12)?), u64::from(be32(sidx, 16)?), 20)
    };
    let count = u16::from_be_bytes(sidx.get(at + 2..at + 4)?.try_into().ok()?) as usize;
    at += 4;
    let mut offset = after + first;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let size = be32(sidx, at)? & 0x7fff_ffff;
        out.push(Fragment {
            offset,
            size,
            start: time as f64 / timescale,
        });
        offset += u64::from(size);
        time += u64::from(be32(sidx, at + 4)?);
        at += 12;
    }
    Some(out)
}

pub(crate) fn fragment_at(fragments: &[Fragment], secs: f64) -> usize {
    fragments
        .partition_point(|f| f.start <= secs)
        .saturating_sub(1)
}

#[derive(Debug, PartialEq)]
pub(crate) struct Sample {
    pub(crate) at: usize,
    pub(crate) size: usize,
    pub(crate) pts: f64,
}

#[cfg(test)]
fn parse_fragment(b: &[u8], track: &Track) -> Vec<Sample> {
    let mut out = Vec::new();
    let mut start = 0usize;
    while let Some(size) = be32(b, start).map(|s| s as usize) {
        if size < 8 || start + size > b.len() {
            break;
        }
        if &b[start + 4..start + 8] == b"moof" {
            parse_moof(&b[start + 8..start + size], start, track, &mut out);
        }
        start += size;
    }
    out
}

fn parse_moof(moof: &[u8], moof_at: usize, track: &Track, out: &mut Vec<Sample>) -> Option<()> {
    parse_moof_samples(
        moof,
        moof_at,
        track.timescale,
        track.default_duration,
        track.start,
        out,
    )
}

pub(crate) fn parse_moof_samples(
    moof: &[u8],
    moof_at: usize,
    timescale: u32,
    default_duration_fallback: u32,
    track_start: i64,
    out: &mut Vec<Sample>,
) -> Option<()> {
    let traf = find(moof, &["traf"])?;
    let tfhd = find(traf, &["tfhd"])?;
    let flags = be32(tfhd, 0)? & 0xff_ffff;
    let mut o = 8usize;
    if flags & 0x1 != 0 {
        o += 8;
    }
    if flags & 0x2 != 0 {
        o += 4;
    }
    let default_duration = if flags & 0x8 != 0 {
        o += 4;
        be32(tfhd, o - 4)?
    } else {
        default_duration_fallback
    };
    let default_size = if flags & 0x10 != 0 { be32(tfhd, o)? } else { 0 };
    let tfdt = find(traf, &["tfdt"])?;
    let mut time = if tfdt[0] == 1 {
        be64(tfdt, 4)? as i64
    } else {
        i64::from(be32(tfdt, 4)?)
    };
    let scale = f64::from(timescale.max(1));
    let mut at = moof_at;
    for trun in boxes(traf)
        .filter(|(kind, _)| *kind == b"trun")
        .map(|(_, body)| body)
    {
        let flags = be32(trun, 0)? & 0xff_ffff;
        let count = be32(trun, 4)? as usize;
        let mut o = 8usize;
        if flags & 0x1 != 0 {
            at = (moof_at as i64 + i64::from(be32(trun, o)? as i32)) as usize;
            o += 4;
        }
        if flags & 0x4 != 0 {
            o += 4;
        }
        for _ in 0..count {
            let duration = if flags & 0x100 != 0 {
                o += 4;
                be32(trun, o - 4)?
            } else {
                default_duration
            };
            let size = if flags & 0x200 != 0 {
                o += 4;
                be32(trun, o - 4)?
            } else {
                default_size
            } as usize;
            if flags & 0x400 != 0 {
                o += 4;
            }
            let offset = if flags & 0x800 != 0 {
                o += 4;
                i64::from(be32(trun, o - 4)? as i32)
            } else {
                0
            };
            out.push(Sample {
                at,
                size,
                pts: (time + offset - track_start) as f64 / scale,
            });
            at += size;
            time += i64::from(duration);
        }
    }
    Some(())
}

fn annex_b(sample: &[u8], nal_len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(sample.len() + 16);
    let mut i = 0usize;
    while i + nal_len <= sample.len() {
        let len = sample[i..i + nal_len]
            .iter()
            .fold(0usize, |n, b| (n << 8) | usize::from(*b));
        i += nal_len;
        let Some(nal) = sample.get(i..i + len) else {
            break;
        };
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(nal);
        i += len;
    }
    out
}

fn disposable(sample: &[u8], nal_len: usize) -> bool {
    let (mut i, mut slices) = (0usize, 0usize);
    while i + nal_len <= sample.len() {
        let len = sample[i..i + nal_len]
            .iter()
            .fold(0usize, |n, b| (n << 8) | usize::from(*b));
        i += nal_len;
        let Some(&header) = sample.get(i) else {
            break;
        };
        if matches!(header & 0x1f, 1 | 5) {
            if (header >> 5) & 3 != 0 {
                return false;
            }
            slices += 1;
        }
        i += len;
    }
    slices > 0
}

fn has_idr_slice(sample: &[u8], nal_len: usize) -> bool {
    let mut i = 0usize;
    while i + nal_len <= sample.len() {
        let len = sample[i..i + nal_len]
            .iter()
            .fold(0usize, |n, b| (n << 8) | usize::from(*b));
        i += nal_len;
        let Some(&header) = sample.get(i) else {
            break;
        };
        if (header & 0x1f) == 5 {
            return true;
        }
        i += len;
    }
    false
}

fn seek_target(
    fragments: &[Fragment],
    current: usize,
    clock: f64,
    showing_from: f64,
) -> Option<usize> {
    let at = fragment_at(fragments, clock);
    let forward = at > current && current < fragments.len();
    let backward = clock < showing_from - SEEK_BACK || (current >= fragments.len() && at < current);
    (backward || forward).then_some(at)
}

#[derive(PartialEq)]
struct Pts(f64);
impl Eq for Pts {}
impl PartialOrd for Pts {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Pts {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        other.0.total_cmp(&self.0)
    }
}

pub(crate) fn url_param<'a>(url: &'a str, name: &str) -> Option<&'a str> {
    let (path, query) = url.split_once('?').unwrap_or((url, ""));
    query
        .split('&')
        .find_map(|p| p.strip_prefix(name)?.strip_prefix('='))
        .or_else(|| {
            let mut parts = path.split('/');
            parts.find(|p| *p == name)?;
            parts.next()
        })
}

/// Switches a googlevideo host to its secondary cluster (`mn=a,b` + `fvip`) after a connection error.
pub(crate) fn second_host(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.split(':').next()?;
    if !host.ends_with(".googlevideo.com") {
        return None;
    }
    let mn = url_param(url, "mn")?
        .replace("%2C", ",")
        .replace("%2c", ",");
    let cluster = mn.split(',').nth(1)?;
    let server = url_param(url, "fvip")?;
    let ok = |s: &str, f: fn(char) -> bool| !s.is_empty() && s.chars().all(f);
    if !cluster.starts_with("sn-")
        || !ok(cluster, |c| c.is_ascii_alphanumeric() || c == '-')
        || !ok(server, |c| c.is_ascii_digit())
    {
        return None;
    }
    let next = format!("rr{server}---{cluster}.googlevideo.com");
    (next != host).then(|| url.replacen(&format!("//{host}"), &format!("//{next}"), 1))
}

const INDEX_CACHE_CAP: usize = 8;
type Fmp4IndexKey = (String, u32, u32, u64, (u64, u64));
type Fmp4IndexEntry = (Fmp4IndexKey, Track, Arc<Vec<Fragment>>);

fn fmp4_index_cache() -> &'static Mutex<VecDeque<Fmp4IndexEntry>> {
    static CACHE: OnceLock<Mutex<VecDeque<Fmp4IndexEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(VecDeque::with_capacity(INDEX_CACHE_CAP)))
}

fn fmp4_index_cache_key(stream: &VideoStream) -> Fmp4IndexKey {
    let id = url_param(&stream.url, "id").unwrap_or("");
    let itag = url_param(&stream.url, "itag").unwrap_or("");
    let clen = url_param(&stream.url, "clen").unwrap_or("");
    let media_id = if id.is_empty() && itag.is_empty() && clen.is_empty() {
        stream.url.clone()
    } else {
        format!("{id}:{itag}:{clen}")
    };
    (
        media_id,
        stream.width,
        stream.height,
        stream.init_end,
        stream.index,
    )
}

fn load_cached_fmp4_index(key: &Fmp4IndexKey) -> Option<(Track, Arc<Vec<Fragment>>)> {
    let guard = fmp4_index_cache().lock().ok()?;
    guard
        .iter()
        .find(|(k, _, _)| k == key)
        .map(|(_, track, frags)| (track.clone(), Arc::clone(frags)))
}

fn store_cached_fmp4_index(key: Fmp4IndexKey, track: &Track, frags: &Arc<Vec<Fragment>>) {
    if let Ok(mut guard) = fmp4_index_cache().lock() {
        guard.retain(|(k, _, _)| k != &key);
        if guard.len() >= INDEX_CACHE_CAP {
            guard.pop_front();
        }
        guard.push_back((key, track.clone(), Arc::clone(frags)));
    }
}

/// Converts planar I420 buffers with arbitrary `(y, u, v)` plane strides into an `egui::ColorImage`.
fn i420_planes_to_image(
    y_plane: &[u8],
    u_plane: &[u8],
    v_plane: &[u8],
    strides: (usize, usize, usize),
    size: (usize, usize),
    colors: Colors,
) -> ColorImage {
    let (vw, vh) = size;
    if vw == 0 || vh == 0 {
        return ColorImage::filled([1, 1], Color32::BLACK);
    }
    let (sy, su, sv) = strides;
    let m = colors.to_rgb();
    let mut pixels = Vec::with_capacity(vw * vh);
    for row in 0..vh {
        let Some(y_row) = y_plane.get(row * sy..row * sy + vw) else {
            break;
        };
        let uv_row_idx = row / 2;
        let u_start = uv_row_idx * su;
        let v_start = uv_row_idx * sv;
        let u_row = &u_plane[u_start.min(u_plane.len())..];
        let v_row = &v_plane[v_start.min(v_plane.len())..];
        let mut col = 0usize;
        while col + 1 < vw {
            let uv_i = col / 2;
            let u = i32::from(*u_row.get(uv_i).unwrap_or(&128)) - 128;
            let v = i32::from(*v_row.get(uv_i).unwrap_or(&128)) - 128;
            let rv = m.rv * v;
            let guv = m.gu * u + m.gv * v;
            let bu = m.bu * u;
            pixels.push(m.luma_chroma(i32::from(y_row[col]), rv, guv, bu));
            pixels.push(m.luma_chroma(i32::from(y_row[col + 1]), rv, guv, bu));
            col += 2;
        }
        if col < vw {
            let uv_i = col / 2;
            let u = *u_row.get(uv_i).unwrap_or(&128);
            let v = *v_row.get(uv_i).unwrap_or(&128);
            pixels.push(m.rgb(i32::from(y_row[col]), u, v));
        }
    }
    pixels.resize(vw * vh, Color32::BLACK);
    ColorImage {
        size: [vw, vh],
        source_size: vec2(vw as f32, vh as f32),
        pixels,
    }
}

enum VideoH264Decoder {
    #[cfg(windows)]
    Mf(MfH264Decoder),
    OpenH264(OpenH264Decoder),
}

impl VideoH264Decoder {
    fn new(params: Vec<u8>, hint_w: u32, hint_h: u32) -> Result<Self> {
        #[cfg(windows)]
        {
            match MfH264Decoder::new(params.clone(), hint_w, hint_h) {
                Ok(dec) => return Ok(Self::Mf(dec)),
                Err(err) => {
                    log::warn!(
                        "Windows Media Foundation H.264 init failed ({err}); falling back to OpenH264"
                    );
                }
            }
        }
        #[cfg(not(windows))]
        let _ = (hint_w, hint_h);
        Ok(Self::OpenH264(OpenH264Decoder::new(params)?))
    }

    fn backend_name(&self) -> &'static str {
        match self {
            #[cfg(windows)]
            Self::Mf(_) => "mf-h264",
            Self::OpenH264(_) => "openh264",
        }
    }

    fn needs_idr_drain(&self) -> bool {
        matches!(self, Self::OpenH264(_))
    }

    fn flush(&mut self) -> Result<()> {
        match self {
            #[cfg(windows)]
            Self::Mf(d) => d.flush(),
            Self::OpenH264(d) => d.flush(),
        }
    }

    fn drain_all(
        &mut self,
        colors: Colors,
        pending: &mut BinaryHeap<Pts>,
        status: &AudioStatus,
        last_out: &mut f64,
        out: &mut Vec<Frame>,
    ) -> Result<()> {
        match self {
            #[cfg(windows)]
            Self::Mf(dec) => dec.drain_all(&mut |yuv| {
                let Some(Pts(pts)) = pending.pop() else {
                    return;
                };
                *last_out = pts;
                let clock = status.position_smooth().as_secs_f64();
                if pts < clock - LATE {
                    return;
                }
                let image = nv12_or_i420_to_image(yuv, colors);
                out.push(Frame { pts, image });
            }),
            Self::OpenH264(dec) => dec.drain_all(&mut |f| {
                let Some(Pts(pts)) = pending.pop() else {
                    return;
                };
                *last_out = pts;
                let clock = status.position_smooth().as_secs_f64();
                if pts < clock - LATE {
                    return;
                }
                let image = i420_planes_to_image(f.y, f.u, f.v, f.strides, f.size, colors);
                out.push(Frame { pts, image });
            }),
        }
    }

    fn decode_to_images(
        &mut self,
        annex_b_sample: &[u8],
        pts_secs: f64,
        params_for_fallback: &[u8],
        hint_w: u32,
        hint_h: u32,
        colors: Colors,
        pending: &mut BinaryHeap<Pts>,
        status: &AudioStatus,
        last_out: &mut f64,
        out: &mut Vec<Frame>,
    ) -> Result<()> {
        let mut decode_err: Option<anyhow::Error> = None;
        match self {
            #[cfg(windows)]
            Self::Mf(dec) => {
                // Keep every in-flight PTS intact for MFT's DPB: truncating `pending` while
                // MFT still holds older frames would stamp emitted frames with future PTS and
                // cause permanent video delay.
                pending.push(Pts(pts_secs));
                dec.decode(annex_b_sample, pts_secs, &mut |yuv| {
                    // Pop strict ascending presentation PTS from the min-heap (not MFT's
                    // FIFO GetSampleTime, which preserves decode order across B-frames).
                    let pts = pending.pop().map(|p| p.0).unwrap_or(pts_secs);
                    *last_out = pts;
                    let clock = status.position_smooth().as_secs_f64();
                    if pts < clock - LATE {
                        return;
                    }
                    let image = nv12_or_i420_to_image(yuv, colors);
                    out.push(Frame { pts, image });
                })?;
                return Ok(());
            }
            Self::OpenH264(dec) => {
                while pending.len() >= MAX_PENDING_PTS {
                    let _ = pending.pop();
                }
                pending.push(Pts(pts_secs));
                if let Err(err) = dec.decode(annex_b_sample, &mut |f| {
                    let pts = pending.pop().map(|p| p.0).unwrap_or(pts_secs);
                    *last_out = pts;
                    let clock = status.position_smooth().as_secs_f64();
                    if pts < clock - LATE {
                        return;
                    }
                    let image = i420_planes_to_image(f.y, f.u, f.v, f.strides, f.size, colors);
                    out.push(Frame { pts, image });
                }) {
                    decode_err = Some(err);
                }
            }
        }

        if let Some(err) = decode_err {
            #[cfg(windows)]
            {
                log::warn!("OpenH264 decode failed ({err}); switching to Windows MF fallback");
                let mut mf = MfH264Decoder::new(params_for_fallback.to_vec(), hint_w, hint_h)?;
                pending.clear();
                pending.push(Pts(pts_secs));
                mf.decode(annex_b_sample, pts_secs, &mut |yuv| {
                    let pts = pending.pop().map(|p| p.0).unwrap_or(pts_secs);
                    *last_out = pts;
                    let clock = status.position_smooth().as_secs_f64();
                    if pts < clock - LATE {
                        return;
                    }
                    let image = nv12_or_i420_to_image(yuv, colors);
                    out.push(Frame { pts, image });
                })?;
                *self = Self::Mf(mf);
                return Ok(());
            }
            #[cfg(not(windows))]
            {
                let _ = (params_for_fallback, hint_w, hint_h);
                return Err(err);
            }
        }
        Ok(())
    }
}

#[cfg(windows)]
fn nv12_or_i420_to_image(yuv: &DecodedYuvRef<'_>, colors: Colors) -> ColorImage {
    let m = colors.to_rgb();
    let (vw, vh) = (yuv.vis_w, yuv.vis_h);
    if vw == 0 || vh == 0 {
        return ColorImage::filled([1, 1], Color32::BLACK);
    }
    let mut pixels = Vec::with_capacity(vw * vh);
    let s = yuv.stride;
    let cx = yuv.crop_x;
    let uv_base = yuv.coded_h * s;

    if yuv.is_i420 {
        let uv_stride = s / 2;
        let u_base = uv_base;
        let v_base = u_base + (yuv.coded_h / 2) * uv_stride;
        for row in 0..vh {
            let sy = yuv.crop_y + row;
            let y_row = &yuv.data[sy * s + cx..sy * s + cx + vw];
            let uv_y = (sy / 2) * uv_stride;
            let u_row = &yuv.data[u_base + uv_y..];
            let v_row = &yuv.data[v_base + uv_y..];
            let mut col = 0usize;
            if (cx & 1) != 0 && col < vw {
                let uv_i = cx / 2;
                pixels.push(m.rgb(i32::from(y_row[col]), u_row[uv_i], v_row[uv_i]));
                col += 1;
            }
            while col + 1 < vw {
                let uv_i = (cx + col) / 2;
                let u = i32::from(u_row[uv_i]) - 128;
                let v = i32::from(v_row[uv_i]) - 128;
                let rv = m.rv * v;
                let guv = m.gu * u + m.gv * v;
                let bu = m.bu * u;
                pixels.push(m.luma_chroma(i32::from(y_row[col]), rv, guv, bu));
                pixels.push(m.luma_chroma(i32::from(y_row[col + 1]), rv, guv, bu));
                col += 2;
            }
            if col < vw {
                let uv_i = (cx + col) / 2;
                pixels.push(m.rgb(i32::from(y_row[col]), u_row[uv_i], v_row[uv_i]));
            }
        }
    } else {
        for row in 0..vh {
            let sy = yuv.crop_y + row;
            let y_row = &yuv.data[sy * s + cx..sy * s + cx + vw];
            let uv_row = &yuv.data[uv_base + (sy / 2) * s..];
            let mut col = 0usize;
            if (cx & 1) != 0 && col < vw {
                let uv_i = (cx / 2) * 2;
                pixels.push(m.rgb(i32::from(y_row[col]), uv_row[uv_i], uv_row[uv_i + 1]));
                col += 1;
            }
            while col + 1 < vw {
                let uv_i = cx + col;
                let u = i32::from(uv_row[uv_i]) - 128;
                let v = i32::from(uv_row[uv_i + 1]) - 128;
                let rv = m.rv * v;
                let guv = m.gu * u + m.gv * v;
                let bu = m.bu * u;
                pixels.push(m.luma_chroma(i32::from(y_row[col]), rv, guv, bu));
                pixels.push(m.luma_chroma(i32::from(y_row[col + 1]), rv, guv, bu));
                col += 2;
            }
            if col < vw {
                let uv_i = ((cx + col) / 2) * 2;
                pixels.push(m.rgb(i32::from(y_row[col]), uv_row[uv_i], uv_row[uv_i + 1]));
            }
        }
    }

    ColorImage {
        size: [vw, vh],
        source_size: vec2(vw as f32, vh as f32),
        pixels,
    }
}

// ---------------------------------------------------------------------------- UI helpers

pub struct Frame {
    pub pts: f64,
    pub image: ColorImage,
}

pub const GLOW_SIZE: [usize; 2] = [32, 18];

/// Downsamples `frame` to a 32x18 RGB grid in `0.0..=255.0` for ambient glow smoothing.
pub fn glow_colors(frame: &ColorImage) -> Vec<[f32; 3]> {
    let ([w, h], [gw, gh]) = (frame.size, GLOW_SIZE);
    if w == 0 || h == 0 || frame.pixels.is_empty() {
        return vec![[0.0; 3]; gw * gh];
    }
    let mut out = Vec::with_capacity(gw * gh);
    for gy in 0..gh {
        for gx in 0..gw {
            let mut sum = [0.0f32; 3];
            for (ox, oy) in [(1, 1), (3, 1), (1, 3), (3, 3)] {
                let (x, y) = ((gx * 4 + ox) * w / (gw * 4), (gy * 4 + oy) * h / (gh * 4));
                let c = frame.pixels[y * w + x];
                sum[0] += f32::from(c.r()) / 4.0;
                sum[1] += f32::from(c.g()) / 4.0;
                sum[2] += f32::from(c.b()) / 4.0;
            }
            out.push(sum);
        }
    }
    out
}

/// Detects non-black content UV bounds inside `frame` to crop letterbox / pillarbox bars.
pub fn content_uv(frame: &ColorImage) -> Option<Rect> {
    let [w, h] = frame.size;
    if w < 32 || h < 32 || frame.pixels.len() < w * h {
        return None;
    }
    let dark = |c: Color32| c.r().max(c.g()).max(c.b()) < 28;
    let col = |x: usize| {
        (0..h)
            .step_by((h / 48).max(1))
            .all(|y| dark(frame.pixels[y * w + x]))
    };
    let row = |y: usize| {
        (0..w)
            .step_by((w / 64).max(1))
            .all(|x| dark(frame.pixels[y * w + x]))
    };
    let (cap_x, cap_y) = (w / 4, h / 4);
    let left = (0..cap_x).take_while(|&x| col(x)).count();
    let right = (0..cap_x).take_while(|&x| col(w - 1 - x)).count();
    let top = (0..cap_y).take_while(|&y| row(y)).count();
    let bottom = (0..cap_y).take_while(|&y| row(h - 1 - y)).count();
    if (left == cap_x && right == cap_x) || (top == cap_y && bottom == cap_y) {
        return None;
    }
    let bar = |a: usize, b: usize, size: usize| match a.min(b) {
        n if n * 100 < size => 0,
        n => (n + 2).min(size / 4),
    };
    let (x, y) = (bar(left, right, w), bar(top, bottom, h));
    Some(Rect::from_min_max(
        Pos2::new(x as f32 / w as f32, y as f32 / h as f32),
        Pos2::new(1.0 - x as f32 / w as f32, 1.0 - y as f32 / h as f32),
    ))
}

// ---------------------------------------------------------------------------- Player & threads

#[derive(Default)]
struct Shared {
    frames: Mutex<VecDeque<Frame>>,
    taken: Condvar,
    stop: AtomicBool,
    failed: AtomicBool,
    shown_any: AtomicBool,
}

impl Shared {
    fn nap(&self, wait: impl FnOnce(&VecDeque<Frame>) -> bool, most: Duration) {
        let frames = self.frames.lock().unwrap();
        if self.stop.load(Ordering::Relaxed) || !wait(&frames) {
            return;
        }
        drop(self.taken.wait_timeout(frames, most).unwrap());
    }

    fn took(&self) {
        self.taken.notify_all();
    }

    fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
        drop(self.frames.lock().unwrap());
        self.taken.notify_all();
    }
}

pub struct Player {
    shared: Arc<Shared>,
    status: Arc<AudioStatus>,
    height: u32,
}

impl Player {
    pub fn start<H>(stream: VideoStream, _http: H, status: Arc<AudioStatus>) -> Self {
        let height = stream.height;
        let shared = Arc::new(Shared::default());
        if stream.init_end > 0 && stream.index.1 > stream.index.0 {
            let s = shared.clone();
            let clock = status.clone();
            std::thread::Builder::new()
                .name("yourust-video-fmp4".into())
                .spawn(move || {
                    if let Err(e) = run_fmp4(&stream, &clock, &s) {
                        log::warn!("video fmp4 decoder stopped: {e:#}");
                        s.failed.store(true, Ordering::Relaxed);
                    }
                })
                .ok();
        } else {
            shared.failed.store(true, Ordering::Relaxed);
        }
        Self {
            shared,
            status,
            height,
        }
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn take_due(&self) -> Option<Frame> {
        if self.shared.failed.load(Ordering::Relaxed) {
            return None;
        }
        let now = self.status.position_smooth().as_secs_f64();
        let mut frames = self.shared.frames.lock().unwrap_or_else(|p| p.into_inner());
        let mut due = None;
        while frames.front().is_some_and(|f| f.pts <= now) {
            due = frames.pop_front();
        }
        if due.is_none()
            && (!self.shared.shown_any.load(Ordering::Relaxed)
                || !self.status.playing.load(Ordering::Relaxed))
            && frames.front().is_some_and(|f| f.pts <= now + 0.2)
        {
            due = frames.pop_front();
        }
        drop(frames);
        if due.is_some() {
            self.shared.shown_any.store(true, Ordering::Relaxed);
            self.shared.took();
        }
        due
    }

    pub fn failed(&self) -> bool {
        self.shared.failed.load(Ordering::Relaxed)
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.shared.stop();
    }
}

fn download_range_all(
    http: &DefaultHttpTransport,
    url: &mut String,
    ua: &str,
    from: u64,
    to: u64,
) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity((to.saturating_sub(from) + 1) as usize);
    let mut tries = 0u32;
    loop {
        let at = from + out.len() as u64;
        if at > to {
            return Ok(out);
        }
        let range_url = crate::audio::native_append_range_query(url, at, to);
        let headers = [("User-Agent", ua)];
        match http.stream_bytes(&range_url, &headers, |chunk| {
            out.extend_from_slice(chunk);
            true
        }) {
            Ok(status) if (200..300).contains(&status) => {
                if from + out.len() as u64 > to {
                    return Ok(out);
                }
                tries += 1;
                if tries >= 3 {
                    anyhow::bail!(
                        "short HTTP range response ({} / {})",
                        out.len(),
                        to - from + 1
                    );
                }
            }
            Ok(status) => anyhow::bail!("video range HTTP {status}"),
            Err(err) => {
                if is_transport_timeout_or_connect(&err)
                    && let Some(next_url) = second_host(url)
                {
                    log::warn!("video host unreachable, switching to fallback cluster");
                    *url = next_url;
                    continue;
                }
                tries += 1;
                if tries >= 3 {
                    return Err(err.into());
                }
            }
        }
    }
}

fn is_transport_timeout_or_connect(err: &SourceError) -> bool {
    matches!(err, SourceError::Http(msg) if msg.contains("WinHttpSendRequest") || msg.contains("WinHttpReceiveResponse") || msg.contains("WinHttpConnect") || msg.contains("timed out"))
}

#[allow(clippy::too_many_lines)]
fn load_fmp4_track_and_index(
    http: &DefaultHttpTransport,
    stream: &VideoStream,
    url: &mut String,
) -> Result<(Track, Arc<Vec<Fragment>>)> {
    let ua = stream.user_agent.as_deref().unwrap_or(DEFAULT_UA);
    let cache_key = fmp4_index_cache_key(stream);
    if let Some(cached) = load_cached_fmp4_index(&cache_key) {
        log::info!(
            "video fmp4-h264 index cache hit: {}x{}, {} fragments",
            stream.width,
            stream.height,
            cached.1.len()
        );
        return Ok(cached);
    }
    let start = download_range_all(http, url, ua, 0, stream.index.1)?;
    let head = start
        .get(..=stream.init_end as usize)
        .ok_or_else(|| anyhow::anyhow!("short fmp4 init header"))?;
    let index = start
        .get(stream.index.0 as usize..)
        .ok_or_else(|| anyhow::anyhow!("short fmp4 sidx index"))?;
    let track = parse_track(find(head, &["moov"]).ok_or_else(|| anyhow::anyhow!("missing moov"))?)
        .ok_or_else(|| anyhow::anyhow!("not H.264 in fMP4"))?;
    let fragments = Arc::new(
        find(index, &["sidx"])
            .and_then(|s| parse_index(s, stream.index.1 + 1))
            .filter(|f| !f.is_empty())
            .ok_or_else(|| anyhow::anyhow!("missing or empty sidx"))?,
    );
    store_cached_fmp4_index(cache_key, &track, &fragments);
    log::info!(
        "video fmp4-h264 ready: {}x{}, {} fragments",
        stream.width,
        stream.height,
        fragments.len()
    );
    Ok((track, fragments))
}

fn try_failover_video_stream(
    current: &VideoStream,
    tried_clients: &mut Vec<&'static str>,
) -> Option<VideoStream> {
    if current.client_name == "VISIONOS" {
        crate::audio::shared_stream_client().mark_visionos_video_throttled();
    }
    if !current.client_name.is_empty() && !tried_clients.contains(&current.client_name) {
        tried_clients.push(current.client_name);
    }
    if current.video_id.is_empty() || tried_clients.len() >= 4 {
        return None;
    }
    let client = crate::audio::shared_stream_client();
    let fmp4 = client
        .resolve_video_fmp4_excluding(&current.video_id, current.max_height, tried_clients)
        .ok()?;
    log::info!(
        "video fmp4-h264 failing over {} -> {} for {} ({}x{})",
        current.client_name,
        fmp4.client_name,
        current.video_id,
        fmp4.width,
        fmp4.height
    );
    Some(VideoStream {
        video_id: current.video_id.clone(),
        max_height: current.max_height,
        client_name: fmp4.client_name,
        url: fmp4.url,
        width: fmp4.width,
        height: fmp4.height,
        init_end: fmp4.init_end,
        index: fmp4.index,
        user_agent: Some(fmp4.user_agent),
    })
}

fn push_decoded_frames(
    decoded_batch: &mut Vec<Frame>,
    shared: &Shared,
    status: &AudioStatus,
    fragments: &[Fragment],
    current_frag: usize,
    waiting_since: &mut Option<(std::time::Instant, f64)>,
    restart: &mut Option<usize>,
    showing_from: &impl Fn(f64) -> f64,
) -> bool {
    for frame in decoded_batch.drain(..) {
        let pts = frame.pts;
        loop {
            if shared.stop.load(Ordering::Relaxed) {
                return false;
            }
            let now = status.position_smooth().as_secs_f64();
            if let Some(target_frag) =
                seek_target(fragments, current_frag, now, showing_from(pts).min(pts))
            {
                *restart = Some(target_frag);
                return false;
            }
            if shared
                .frames
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .len()
                < READY
            {
                break;
            }
            shared.nap(|f| f.len() >= READY, LOOK_EVERY);
        }
        shared
            .frames
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push_back(frame);
        if let Some((since, from)) = waiting_since.take() {
            log::info!(
                "video fmp4-h264: first frame {:.0} ms after starting at {from:.1} s",
                since.elapsed().as_secs_f64() * 1000.0
            );
        }
    }
    true
}

#[allow(clippy::too_many_lines)]
fn run_fmp4(initial_stream: &VideoStream, status: &AudioStatus, shared: &Shared) -> Result<()> {
    let http = DefaultHttpTransport::new();
    let mut stream = initial_stream.clone();
    let mut tried_clients: Vec<&'static str> = Vec::new();
    let mut url = stream.url.clone();

    let (mut track, mut fragments) = loop {
        match load_fmp4_track_and_index(&http, &stream, &mut url) {
            Ok(pair) => break pair,
            Err(err) => {
                if let Some(next_stream) = try_failover_video_stream(&stream, &mut tried_clients) {
                    log::warn!(
                        "video init/index failed on {} ({err}); retrying {}",
                        stream.client_name,
                        next_stream.client_name
                    );
                    stream = next_stream;
                    url = stream.url.clone();
                    continue;
                }
                return Err(err);
            }
        }
    };

    let mut decoder = VideoH264Decoder::new(track.params.clone(), stream.width, stream.height)?;
    log::info!("video fmp4-h264 decoder={}", decoder.backend_name());
    let mut next = fragment_at(&fragments, status.position_smooth().as_secs_f64());
    let mut pending: BinaryHeap<Pts> = BinaryHeap::new();
    let mut last_out = fragments[next].start;
    let mut restart: Option<usize> = None;
    let mut waiting_since = Some((std::time::Instant::now(), fragments[next].start));
    let mut decoded_batch = Vec::with_capacity(4);
    let showing_from = |last_out: f64| {
        shared
            .frames
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .front()
            .map_or(last_out, |f| f.pts)
    };

    'play: while !shared.stop.load(Ordering::Relaxed) {
        let ua = stream.user_agent.as_deref().unwrap_or(DEFAULT_UA);
        let clock = status.position_smooth().as_secs_f64();
        if let Some(at) = restart
            .take()
            .or_else(|| seek_target(&fragments, next, clock, showing_from(last_out)))
        {
            next = at;
            last_out = fragments[at].start;
            waiting_since = Some((std::time::Instant::now(), clock));
            decoder.flush()?;
            pending.clear();
            shared
                .frames
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clear();
            shared.shown_any.store(false, Ordering::Relaxed);
        }
        if next >= fragments.len() {
            shared.nap(|_| true, LOOK_EVERY);
            continue;
        }
        if shared
            .frames
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .len()
            >= READY
        {
            shared.nap(|f| f.len() >= READY, LOOK_EVERY);
            continue;
        }

        let frag = fragments[next];
        next += 1;
        let frag_to = frag.offset + u64::from(frag.size) - 1;
        let mut bytes = Vec::with_capacity(frag.size as usize);
        let mut samples: Vec<Sample> = Vec::new();
        let mut parsed_end = 0usize;
        let mut done = 0usize;
        let mut tries = 0u32;
        let mut aborted_for_seek = false;
        let mut need_failover: Option<anyhow::Error> = None;

        while frag.offset + (bytes.len() as u64) <= frag_to {
            if shared.stop.load(Ordering::Relaxed) {
                break 'play;
            }
            let at = frag.offset + (bytes.len() as u64);
            let range_url = crate::audio::native_append_range_query(&url, at, frag_to);
            let headers = [("User-Agent", ua)];
            let mut inner_err: Option<anyhow::Error> = None;

            let res = http.stream_bytes(&range_url, &headers, |chunk| {
                bytes.extend_from_slice(chunk);
                while let Some(size) = be32(&bytes, parsed_end).map(|s| s as usize) {
                    if size < 8 || parsed_end + size > bytes.len() {
                        break;
                    }
                    if &bytes[parsed_end + 4..parsed_end + 8] == b"moof" {
                        parse_moof(
                            &bytes[parsed_end + 8..parsed_end + size],
                            parsed_end,
                            &track,
                            &mut samples,
                        );
                    }
                    parsed_end += size;
                }
                while let Some(sample) = samples.get(done).filter(|s| s.at + s.size <= bytes.len())
                {
                    done += 1;
                    let data = &bytes[sample.at..sample.at + sample.size];
                    let clock = status.position_smooth().as_secs_f64();
                    if let Some(target_frag) =
                        seek_target(&fragments, next - 1, clock, showing_from(last_out))
                    {
                        restart = Some(target_frag);
                        aborted_for_seek = true;
                        return false;
                    }
                    if sample.pts < clock - LATE && disposable(data, track.nal_len) {
                        continue;
                    }
                    // Drain DPB before any IDR keyframe only on OpenH264 (`Flush::NoFlush`) so
                    // orphaned PTS entries never accumulate across GOP boundaries; Windows MFT
                    // streams continuously across GOPs without mid-stream `COMMAND_DRAIN`.
                    if decoder.needs_idr_drain()
                        && has_idr_slice(data, track.nal_len)
                        && !pending.is_empty()
                    {
                        decoded_batch.clear();
                        let _ = decoder.drain_all(
                            track.colors,
                            &mut pending,
                            status,
                            &mut last_out,
                            &mut decoded_batch,
                        );
                        pending.clear();
                        if !push_decoded_frames(
                            &mut decoded_batch,
                            shared,
                            status,
                            &fragments,
                            next - 1,
                            &mut waiting_since,
                            &mut restart,
                            &showing_from,
                        ) {
                            aborted_for_seek = restart.is_some();
                            return false;
                        }
                    }
                    decoded_batch.clear();
                    if let Err(err) = decoder.decode_to_images(
                        &annex_b(data, track.nal_len),
                        sample.pts,
                        &track.params,
                        stream.width,
                        stream.height,
                        track.colors,
                        &mut pending,
                        status,
                        &mut last_out,
                        &mut decoded_batch,
                    ) {
                        inner_err = Some(err);
                        return false;
                    }
                    if !push_decoded_frames(
                        &mut decoded_batch,
                        shared,
                        status,
                        &fragments,
                        next - 1,
                        &mut waiting_since,
                        &mut restart,
                        &showing_from,
                    ) {
                        aborted_for_seek = restart.is_some();
                        return false;
                    }
                }
                true
            });

            if let Some(err) = inner_err {
                return Err(err);
            }
            if aborted_for_seek || shared.stop.load(Ordering::Relaxed) {
                break;
            }
            match res {
                Ok(status_code) if (200..300).contains(&status_code) => {
                    if frag.offset + (bytes.len() as u64) > frag_to {
                        break;
                    }
                    tries += 1;
                    if tries >= 3 {
                        need_failover = Some(anyhow::anyhow!(
                            "fragment stream truncated after 3 attempts"
                        ));
                        break;
                    }
                }
                Ok(status_code) => {
                    need_failover = Some(anyhow::anyhow!("fragment HTTP {status_code}"));
                    break;
                }
                Err(err) => {
                    if is_transport_timeout_or_connect(&err)
                        && let Some(next_url) = second_host(&url)
                    {
                        log::warn!("video fragment host failed, trying fallback host");
                        url = next_url;
                        continue;
                    }
                    tries += 1;
                    if tries >= 3 {
                        need_failover = Some(err.into());
                        break;
                    }
                }
            }
        }

        if let Some(err) = need_failover {
            if let Some(next_stream) = try_failover_video_stream(&stream, &mut tried_clients) {
                let mut next_url = next_stream.url.clone();
                match load_fmp4_track_and_index(&http, &next_stream, &mut next_url) {
                    Ok((new_track, new_fragments)) => {
                        let new_dec = VideoH264Decoder::new(
                            new_track.params.clone(),
                            next_stream.width,
                            next_stream.height,
                        )?;
                        let target_at =
                            fragment_at(&new_fragments, status.position_smooth().as_secs_f64());
                        stream = next_stream;
                        url = next_url;
                        track = new_track;
                        fragments = new_fragments;
                        decoder = new_dec;
                        pending.clear();
                        restart = Some(target_at);
                        continue 'play;
                    }
                    Err(load_err) => {
                        log::warn!(
                            "video failover load failed on {}: {load_err}",
                            next_stream.client_name
                        );
                    }
                }
            }
            return Err(err);
        }

        // Flush remaining DPB frames cleanly at the end of the final fragment.
        if !aborted_for_seek && next >= fragments.len() && !pending.is_empty() {
            decoded_batch.clear();
            let _ = decoder.drain_all(
                track.colors,
                &mut pending,
                status,
                &mut last_out,
                &mut decoded_batch,
            );
            pending.clear();
            let _ = push_decoded_frames(
                &mut decoded_batch,
                shared,
                status,
                &fragments,
                next.saturating_sub(1),
                &mut waiting_since,
                &mut restart,
                &showing_from,
            );
        }
    }

    Ok(())
}

pub struct Loop;

impl Loop {
    pub fn start<H>(_url: String, _http: H, _side: u32) -> Self {
        Self
    }

    pub fn take_due(&mut self, _now: f64, _playing: bool) -> Option<Frame> {
        None
    }

    pub fn failed(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        v.extend_from_slice(kind);
        v.extend_from_slice(body);
        v
    }

    fn u32s(values: &[u32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_be_bytes()).collect()
    }

    #[test]
    fn glow_colors_samples_grid_in_0_to_255_range() {
        let pixels = vec![Color32::from_rgb(120, 60, 30); 64 * 36];
        let img = ColorImage {
            size: [64, 36],
            source_size: vec2(64.0, 36.0),
            pixels,
        };
        let colors = glow_colors(&img);
        assert_eq!(colors.len(), GLOW_SIZE[0] * GLOW_SIZE[1]);
        assert!((colors[0][0] - 120.0).abs() < 0.01);
        assert!((colors[0][1] - 60.0).abs() < 0.01);
        assert!((colors[0][2] - 30.0).abs() < 0.01);
    }

    #[test]
    fn content_uv_crops_letterbox_bars() {
        let (w, h) = (160, 90);
        let mut pixels = vec![Color32::BLACK; w * h];
        for y in 15..75 {
            for x in 20..140 {
                pixels[y * w + x] = Color32::from_rgb(200, 200, 200);
            }
        }
        let img = ColorImage {
            size: [w, h],
            source_size: vec2(w as f32, h as f32),
            pixels,
        };
        let uv = content_uv(&img).expect("letterboxed image should report content UV");
        assert!((uv.left() - 22.0 / 160.0).abs() < 1e-4);
        assert!((uv.right() - 138.0 / 160.0).abs() < 1e-4);
        assert!((uv.top() - 17.0 / 90.0).abs() < 1e-4);
        assert!((uv.bottom() - 73.0 / 90.0).abs() < 1e-4);
    }

    const SPS_360: [u8; 29] = [
        0x67, 0x4d, 0x40, 0x1e, 0xe8, 0x80, 0x50, 0x17, 0xfc, 0xb8, 0x0b, 0x50, 0x10, 0x10, 0x14,
        0x00, 0x00, 0x03, 0x00, 0x04, 0x00, 0x00, 0x03, 0x00, 0xc8, 0x3c, 0x58, 0xb4, 0x48,
    ];

    #[test]
    fn sps_vui_and_tv_bt709_colors_convert_accurately() {
        let tv_709 = Colors {
            full_range: false,
            bt601: false,
        };
        assert_eq!(sps_colors(&SPS_360), Some(tv_709));
        let tv = tv_709.to_rgb();
        assert_eq!(tv.rgb(16, 128, 128), Color32::BLACK);
        assert_eq!(tv.rgb(235, 128, 128), Color32::WHITE);
        let [r, g, b, _] = tv.rgb(63, 102, 240).to_array();
        assert!(r >= 253 && g <= 2 && b <= 2, "{r} {g} {b}");
    }

    #[test]
    fn parses_sidx_fragments_moof_samples_annex_b_and_disposable_slices() {
        let mut sidx = u32s(&[0, 1, 1000, 0, 10]);
        sidx.extend_from_slice(&[0, 0, 0, 2]);
        sidx.extend(u32s(&[500, 5000, 0, 700, 4000, 0]));
        let frags = parse_index(&sidx, 100).unwrap();
        assert_eq!(
            frags,
            [
                Fragment {
                    offset: 110,
                    size: 500,
                    start: 0.0
                },
                Fragment {
                    offset: 610,
                    size: 700,
                    start: 5.0
                }
            ]
        );
        assert_eq!(fragment_at(&frags, 4.9), 0);
        assert_eq!(fragment_at(&frags, 5.0), 1);

        let track = Track {
            params: vec![],
            nal_len: 4,
            timescale: 1000,
            default_duration: 40,
            start: 80,
            colors: Colors::default(),
        };
        let tfhd = boxed(b"tfhd", &u32s(&[0, 1]));
        let tfdt = boxed(b"tfdt", &u32s(&[0, 0]));
        let trun = boxed(
            b"trun",
            &u32s(&[0x1 | 0x200 | 0x800, 2, 500, 10, 80, 20, 120]),
        );
        let traf = boxed(b"traf", &[tfhd, tfdt, trun].concat());
        let moof = boxed(b"moof", &traf);
        let samples = parse_fragment(&moof, &track);
        assert_eq!(
            samples,
            [
                Sample {
                    at: 500,
                    size: 10,
                    pts: 0.0
                },
                Sample {
                    at: 510,
                    size: 20,
                    pts: 0.08
                }
            ]
        );

        let raw_nal = [0, 0, 0, 2, 0x01, 0xAA];
        assert_eq!(annex_b(&raw_nal, 4), [0, 0, 0, 1, 0x01, 0xAA]);
        assert!(disposable(&raw_nal, 4));
        assert!(!disposable(&[0, 0, 0, 2, 0x21, 0xAA], 4));
        assert_eq!(seek_target(&frags, 0, 6.0, 0.0), Some(1));
        assert_eq!(seek_target(&frags, 1, 2.0, 5.0), Some(0));
    }

    #[test]
    fn switches_to_second_googlevideo_host_on_failure() {
        let u = "https://rr4---sn-a5mekn6k.googlevideo.com/videoplayback?mn=sn-a5mekn6k%2Csn-o097znsz&fvip=2";
        assert_eq!(
            second_host(u).as_deref(),
            Some(
                "https://rr2---sn-o097znsz.googlevideo.com/videoplayback?mn=sn-a5mekn6k%2Csn-o097znsz&fvip=2"
            )
        );
    }

    #[cfg(windows)]
    #[test]
    fn converts_nv12_with_display_aperture_crop_to_rgb_image() {
        // 16x16 coded NV12 (256 Y + 128 UV) cropped to 9x6 at odd offset (1, 2).
        let (cw, ch, stride) = (16usize, 16usize, 16usize);
        let mut data = vec![63u8; cw * ch];
        data.extend(std::iter::repeat_n([102u8, 240u8], (cw * ch) / 4).flatten());
        let yuv = DecodedYuvRef {
            coded_h: ch,
            crop_x: 1,
            crop_y: 2,
            vis_w: 9,
            vis_h: 6,
            stride,
            is_i420: false,
            data: &data,
        };
        let img = nv12_or_i420_to_image(&yuv, Colors::default());
        assert_eq!(img.size, [9, 6]);
        assert!(img.pixels[0].r() >= 253 && img.pixels[0].g() <= 2);
        assert!(img.pixels[8].r() >= 253 && img.pixels[8].g() <= 2);
    }

    #[test]
    fn pending_pts_heap_emits_b_frame_reorder_in_strict_ascending_order() {
        let decode_order = [0.0, 0.133, 0.067, 0.033, 0.100];
        let mut heap: BinaryHeap<Pts> = BinaryHeap::new();
        for pts in decode_order {
            heap.push(Pts(pts));
        }
        let mut emitted = Vec::new();
        while let Some(Pts(pts)) = heap.pop() {
            emitted.push(pts);
        }
        assert_eq!(emitted, vec![0.0, 0.033, 0.067, 0.100, 0.133]);
    }

    #[cfg(windows)]
    #[test]
    fn mf_h264_decoder_creates_and_flushes_cleanly() {
        let mut dec = MfH264Decoder::new(Vec::new(), 640, 360)
            .expect("CMSH264DecoderMFT should initialize on Windows");
        dec.flush().expect("MFT flush succeeds");
    }

    #[test]
    fn openh264_roundtrip_decodes_encoded_frame_with_padded_strides() {
        use openh264::encoder::Encoder;
        use openh264::formats::YUVBuffer;

        let (w, h) = (64usize, 64usize);
        let yuv_in = YUVBuffer::from_rgb_source(openh264::formats::RgbSliceU8::new(
            &vec![200u8; w * h * 3]
                .chunks_exact(3)
                .enumerate()
                .flat_map(|(i, _)| {
                    let row = i / w;
                    if row < h / 2 {
                        [220u8, 40, 40]
                    } else {
                        [40u8, 180, 220]
                    }
                })
                .collect::<Vec<_>>(),
            (w, h),
        ));
        let mut enc = Encoder::new().expect("OpenH264 encoder init");
        let bitstream = enc.encode(&yuv_in).expect("OpenH264 encode");
        let annex_b_bytes = bitstream.to_vec();

        let mut dec = OpenH264Decoder::new(Vec::new()).expect("OpenH264 decoder init");
        let mut images = Vec::new();
        dec.decode(&annex_b_bytes, &mut |f| {
            images.push(i420_planes_to_image(
                f.y,
                f.u,
                f.v,
                f.strides,
                f.size,
                Colors {
                    full_range: false,
                    bt601: true,
                },
            ));
        })
        .expect("OpenH264 decode");
        dec.drain_all(&mut |f| {
            images.push(i420_planes_to_image(
                f.y,
                f.u,
                f.v,
                f.strides,
                f.size,
                Colors {
                    full_range: false,
                    bt601: true,
                },
            ));
        })
        .expect("OpenH264 drain");

        assert!(!images.is_empty(), "expected at least 1 decoded frame");
        let img = &images[0];
        assert_eq!(img.size, [w, h]);
        let top = img.pixels[w * 8 + w / 2];
        let bot = img.pixels[w * 56 + w / 2];
        assert!(
            top.r() > top.b() + 50,
            "expected reddish top half, got {top:?}"
        );
        assert!(
            bot.b() > bot.r() + 50,
            "expected bluish bottom half, got {bot:?}"
        );
    }

    #[test]
    fn fmp4_index_cache_key_ignores_host_and_matches_across_restarts() {
        let mk = |host: &str| VideoStream {
            video_id: "abc123".into(),
            max_height: 720,
            client_name: "VISIONOS",
            url: format!(
                "https://{host}.googlevideo.com/videoplayback?id=abc123&itag=136&clen=987654&mn=sn-a%2Csn-b&fvip=2"
            ),
            width: 1280,
            height: 720,
            init_end: 740,
            index: (741, 1999),
            user_agent: None,
        };
        assert_eq!(
            fmp4_index_cache_key(&mk("rr1---sn-a")),
            fmp4_index_cache_key(&mk("rr2---sn-b"))
        );
    }

    #[test]
    fn has_idr_slice_and_seek_target_cover_gop_and_eof_backward_seek() {
        let idr = [0, 0, 0, 2, 0x65, 0x88];
        let non_idr = [0, 0, 0, 2, 0x41, 0x9a];
        assert!(has_idr_slice(&idr, 4));
        assert!(!has_idr_slice(&non_idr, 4));

        let frags = [
            Fragment {
                offset: 100,
                size: 500,
                start: 0.0,
            },
            Fragment {
                offset: 600,
                size: 500,
                start: 5.0,
            },
            Fragment {
                offset: 1100,
                size: 500,
                start: 10.0,
            },
        ];
        // Forward seek
        assert_eq!(seek_target(&frags, 0, 11.0, 0.0), Some(2));
        // Backward seek (> SEEK_BACK = 0.5s)
        assert_eq!(seek_target(&frags, 1, 4.4, 5.0), Some(0));
        // Backward seek from past EOF (`current >= fragments.len()`)
        assert_eq!(seek_target(&frags, 3, 2.0, 14.0), Some(0));
        // Small backward jitter (<= SEEK_BACK = 0.5s) stays put
        assert_eq!(seek_target(&frags, 1, 4.7, 5.0), None);
    }

    #[cfg(windows)]
    #[test]
    fn video_decoder_prefers_media_foundation_on_windows() {
        let dec = VideoH264Decoder::new(Vec::new(), 640, 360)
            .expect("Windows should initialize Media Foundation H.264 decoder");
        assert_eq!(dec.backend_name(), "mf-h264");
        assert!(!dec.needs_idr_drain());
    }

    #[test]
    fn openh264_multi_idr_drain_keeps_pending_pts_aligned() {
        use openh264::encoder::Encoder;
        use openh264::formats::{RgbSliceU8, YUVBuffer};

        let (w, h) = (64usize, 64usize);
        let red_rgb = [220u8, 40, 40].repeat(w * h);
        let blue_rgb = [40u8, 80, 220].repeat(w * h);
        let mut enc = Encoder::new().expect("OpenH264 encoder init");

        let bs1 = enc
            .encode(&YUVBuffer::from_rgb_source(RgbSliceU8::new(
                &red_rgb,
                (w, h),
            )))
            .expect("encode idr 1")
            .to_vec();
        enc.force_intra_frame();
        let bs2 = enc
            .encode(&YUVBuffer::from_rgb_source(RgbSliceU8::new(
                &blue_rgb,
                (w, h),
            )))
            .expect("encode idr 2")
            .to_vec();

        let mut dec = VideoH264Decoder::OpenH264(
            OpenH264Decoder::new(Vec::new()).expect("OpenH264 decoder init"),
        );
        let status = AudioStatus::default();
        let mut pending = BinaryHeap::new();
        let mut last_out = 0.0;
        let mut out = Vec::new();

        dec.decode_to_images(
            &bs1,
            0.0,
            &[],
            w as u32,
            h as u32,
            Colors::default(),
            &mut pending,
            &status,
            &mut last_out,
            &mut out,
        )
        .expect("decode idr 1");

        // Drain before second IDR just like `run_fmp4`.
        dec.drain_all(
            Colors::default(),
            &mut pending,
            &status,
            &mut last_out,
            &mut out,
        )
        .expect("drain before idr 2");
        pending.clear();

        dec.decode_to_images(
            &bs2,
            5.0,
            &[],
            w as u32,
            h as u32,
            Colors::default(),
            &mut pending,
            &status,
            &mut last_out,
            &mut out,
        )
        .expect("decode idr 2");
        dec.drain_all(
            Colors::default(),
            &mut pending,
            &status,
            &mut last_out,
            &mut out,
        )
        .expect("final drain");

        assert_eq!(out.len(), 2, "expected both IDR frames to be emitted");
        assert!((out[0].pts - 0.0).abs() < 1e-6);
        assert!((out[1].pts - 5.0).abs() < 1e-6);
    }
}
