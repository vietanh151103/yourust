//! Cross-platform audio decoder built on Symphonia (AAC, ALAC, MP3, FLAC, Vorbis, PCM, ISOMP4,
//! MKV/WebM, Ogg, WAV), `rusty-opus` (pure-Rust Opus), and `rubato` (FFT sample-rate conversion).

use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use audioadapter_buffers::direct::InterleavedSlice;
use log::debug;
use rubato::{Fft, FixedSync, Resampler};
use rusty_opus::OpusDecoder;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{
    CODEC_TYPE_AAC, CODEC_TYPE_ALAC, CODEC_TYPE_FLAC, CODEC_TYPE_MP3, CODEC_TYPE_NULL,
    CODEC_TYPE_OPUS, CODEC_TYPE_PCM_F32BE, CODEC_TYPE_PCM_F32LE, CODEC_TYPE_PCM_F64BE,
    CODEC_TYPE_PCM_F64LE, CODEC_TYPE_PCM_S16BE, CODEC_TYPE_PCM_S16LE, CODEC_TYPE_PCM_S24BE,
    CODEC_TYPE_PCM_S24LE, CODEC_TYPE_PCM_S32BE, CODEC_TYPE_PCM_S32LE, CODEC_TYPE_PCM_U8,
    CODEC_TYPE_VORBIS, CodecParameters, Decoder as SymphDecoder, DecoderOptions,
};
use symphonia::core::errors::Error as SymphError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::{Time, TimeBase};

use crate::video::{be32, be64, boxes, find};

/// Maximum samples per channel in one RFC 6716 Opus packet (120 ms at 48 kHz).
const OPUS_MAX_FRAME_SIZE: usize = 5_760;
const OPUS_SAMPLE_RATE: u32 = 48_000;
const RESAMPLER_CHUNK_FRAMES: usize = 1_024;

/// Parsed track metadata from a fragmented MP4 `moov` initialization segment for an AAC audio track.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AudioTrackMeta {
    pub sample_rate: u32,
    pub channels: u16,
    pub timescale: u32,
    pub default_duration: u32,
    pub start: i64,
    pub duration_secs: Option<f64>,
    pub audio_specific_config: Vec<u8>,
}

fn be16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*b.get(at)?, *b.get(at + 1)?]))
}

/// Builds a standard 2-byte ISO 14496-3 AAC-LC `AudioSpecificConfig` from `(sample_rate, channels)`.
pub(crate) fn synthesize_aac_lc_asc(sample_rate: u32, channels: u16) -> Vec<u8> {
    const RATES: [u32; 13] = [
        96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025,
        8_000, 7_350,
    ];
    let freq_idx = RATES.iter().position(|&r| r == sample_rate).unwrap_or(4) as u16;
    let ch = channels.clamp(1, 7);
    let bits: u16 = (2 << 11) | (freq_idx << 7) | (ch << 3);
    bits.to_be_bytes().to_vec()
}

fn read_desc_len(data: &[u8], pos: &mut usize) -> Option<usize> {
    let mut len = 0usize;
    for _ in 0..4 {
        let byte = *data.get(*pos)?;
        *pos += 1;
        len = (len << 7) | usize::from(byte & 0x7f);
        if byte & 0x80 == 0 {
            return Some(len);
        }
    }
    Some(len)
}

fn parse_esds_asc(esds_body: &[u8]) -> Option<Vec<u8>> {
    let mut pos = 4usize;
    while pos < esds_body.len() {
        let tag = *esds_body.get(pos)?;
        pos += 1;
        let len = read_desc_len(esds_body, &mut pos)?;
        let end = pos.saturating_add(len).min(esds_body.len());
        match tag {
            0x03 => {
                if pos + 3 > end {
                    return None;
                }
                let flags = esds_body[pos + 2];
                pos += 3;
                if flags & 0x80 != 0 {
                    pos += 2;
                }
                if flags & 0x40 != 0 {
                    let url_len = usize::from(*esds_body.get(pos)?);
                    pos += 1 + url_len;
                }
                if flags & 0x20 != 0 {
                    pos += 2;
                }
            }
            0x04 => {
                pos = pos.checked_add(13)?;
                if pos > end {
                    return None;
                }
            }
            0x05 => {
                let asc = esds_body.get(pos..end)?;
                return (!asc.is_empty()).then(|| asc.to_vec());
            }
            _ => {
                pos = end;
            }
        }
    }
    None
}

/// Parses AAC track metadata from an MP4 `moov` box (pure Rust, cross-platform).
pub(crate) fn parse_aac_track(moov_or_body: &[u8]) -> Option<AudioTrackMeta> {
    let moov = boxes(moov_or_body)
        .find(|(k, _)| *k == b"moov")
        .map(|(_, body)| body)
        .unwrap_or(moov_or_body);
    let mvhd_duration_secs = find(moov, &["mvhd"]).and_then(|mvhd| {
        let (scale, dur) = if *mvhd.first()? == 1 {
            (be32(mvhd, 20)?, be64(mvhd, 24)?)
        } else {
            (be32(mvhd, 12)?, u64::from(be32(mvhd, 16)?))
        };
        (scale > 0 && dur > 0).then(|| dur as f64 / f64::from(scale))
    });

    for (kind, trak) in boxes(moov) {
        if kind != b"trak" {
            continue;
        }
        let Some(mdia) = find(trak, &["mdia"]) else {
            continue;
        };
        let Some(hdlr) = find(mdia, &["hdlr"]) else {
            continue;
        };
        if hdlr.get(8..12) != Some(b"soun".as_slice()) {
            continue;
        }
        let mdhd = find(mdia, &["mdhd"])?;
        let (timescale, track_dur) = if *mdhd.first()? == 1 {
            (be32(mdhd, 20)?, be64(mdhd, 24)?)
        } else {
            (be32(mdhd, 12)?, u64::from(be32(mdhd, 16)?))
        };
        if timescale == 0 {
            continue;
        }
        let track_id = find(trak, &["tkhd"])
            .and_then(|t| {
                if *t.first()? == 1 {
                    be32(t, 20)
                } else {
                    be32(t, 12)
                }
            })
            .unwrap_or(1);

        let stsd = find(mdia, &["minf", "stbl", "stsd"])?;
        let entry_hdr = stsd.get(8..)?;
        let entry_size = (be32(entry_hdr, 0)? as usize).min(entry_hdr.len());
        let fourcc = entry_hdr.get(4..8)?;
        if fourcc != b"mp4a" && fourcc != b"enca" {
            continue;
        }
        let mp4a_body = entry_hdr.get(8..entry_size)?;
        let channels = be16(mp4a_body, 16).filter(|&c| c > 0).unwrap_or(2);
        let entry_rate = be16(mp4a_body, 24).map(u32::from).filter(|&r| r > 0);
        let sample_rate = entry_rate.unwrap_or(timescale);

        let asc = mp4a_body
            .get(28..)
            .and_then(|children| {
                boxes(children)
                    .find(|(k, _)| *k == b"esds")
                    .map(|(_, b)| b)
                    .or_else(|| {
                        boxes(children)
                            .find(|(k, _)| *k == b"wave")
                            .and_then(|(_, w)| {
                                boxes(w).find(|(k, _)| *k == b"esds").map(|(_, b)| b)
                            })
                    })
            })
            .and_then(parse_esds_asc)
            .unwrap_or_else(|| synthesize_aac_lc_asc(sample_rate, channels));

        let default_duration = find(moov, &["mvex"])
            .and_then(|mvex| {
                boxes(mvex)
                    .filter(|(k, _)| *k == b"trex")
                    .find_map(|(_, trex)| {
                        let id = be32(trex, 4)?;
                        (id == track_id).then(|| be32(trex, 12)).flatten()
                    })
                    .or_else(|| find(mvex, &["trex"]).and_then(|t| be32(t, 12)))
            })
            .unwrap_or(1024);

        let start = find(trak, &["edts", "elst"])
            .and_then(|e| {
                if *e.first()? == 1 {
                    be64(e, 16).map(|v| v as i64)
                } else {
                    be32(e, 12).map(|v| i64::from(v as i32))
                }
            })
            .filter(|v| *v > 0)
            .unwrap_or(0);

        let duration_secs = if track_dur > 0 {
            Some(track_dur as f64 / f64::from(timescale))
        } else {
            mvhd_duration_secs
        };

        return Some(AudioTrackMeta {
            sample_rate,
            channels,
            timescale,
            default_duration,
            start,
            duration_secs,
            audio_specific_config: asc,
        });
    }
    None
}

/// Returns the exact RFC 6716 sample count per channel (at 48 kHz) contained in `packet`.
///
/// `rusty-opus` 0.9.1 divides its `frame_size` argument across the packet's frames, so callers
/// must pass the packet's actual duration rather than the scratch buffer capacity.
pub(crate) fn opus_packet_samples_48k(packet: &[u8]) -> Option<usize> {
    let toc = *packet.first()?;
    let per_frame = rusty_opus::repacketizer::samples_per_frame(toc, OPUS_SAMPLE_RATE as i32);
    if per_frame <= 0 {
        return None;
    }
    let frame_count = match toc & 0x03 {
        0 => 1usize,
        1 | 2 => 2usize,
        _ => usize::from(*packet.get(1)? & 0x3F),
    };
    if frame_count == 0 {
        return None;
    }
    let total = (per_frame as usize).checked_mul(frame_count)?;
    (total <= OPUS_MAX_FRAME_SIZE).then_some(total)
}

/// Extracts `(pre_skip_frames, output_gain_linear)` from an `OpusHead` or ISO-BMFF `dOps` header.
pub(crate) fn parse_opus_header(extra: &[u8]) -> (usize, f32) {
    if extra.len() >= 18 && &extra[..8] == b"OpusHead" {
        let pre_skip = usize::from(u16::from_le_bytes([extra[10], extra[11]]));
        let gain_q78 = i16::from_le_bytes([extra[16], extra[17]]);
        let gain_db = f32::from(gain_q78) / 256.0;
        let gain_lin = if gain_q78 == 0 {
            1.0
        } else {
            10f32.powf(gain_db / 20.0)
        };
        return (pre_skip, gain_lin);
    }
    if extra.len() >= 10 {
        let pre_skip = usize::from(u16::from_be_bytes([extra[2], extra[3]]));
        let gain_q78 = i16::from_be_bytes([extra[8], extra[9]]);
        let gain_db = f32::from(gain_q78) / 256.0;
        let gain_lin = if gain_q78 == 0 {
            1.0
        } else {
            10f32.powf(gain_db / 20.0)
        };
        return (pre_skip, gain_lin);
    }
    (0, 1.0)
}

/// High-quality FFT stereo sample-rate converter backed by `rubato::Fft`.
pub(crate) struct StereoResampler {
    resampler: Fft<f32>,
    in_chunk: usize,
    in_accum: Vec<f32>,
    out_buf: Vec<f32>,
    delay_remaining: usize,
}

impl StereoResampler {
    pub fn new(src_rate: u32, dst_rate: u32) -> Result<Self> {
        let resampler = Fft::<f32>::new(
            src_rate.max(8_000) as usize,
            dst_rate.max(8_000) as usize,
            RESAMPLER_CHUNK_FRAMES,
            2,
            FixedSync::Input,
        )
        .map_err(|e| anyhow!("rubato Fft init failed ({src_rate} -> {dst_rate}): {e}"))?;
        let in_chunk = resampler.input_frames_max();
        let out_max = resampler.output_frames_max();
        let delay_remaining = resampler.output_delay();
        Ok(Self {
            resampler,
            in_chunk,
            in_accum: Vec::with_capacity(in_chunk * 4),
            out_buf: vec![0.0f32; out_max * 2],
            delay_remaining,
        })
    }

    pub fn reset(&mut self) {
        self.resampler.reset();
        self.in_accum.clear();
        self.delay_remaining = self.resampler.output_delay();
    }

    /// Feeds interleaved stereo frames and appends resampled stereo frames to `dst`.
    pub fn push(&mut self, stereo_in: &[f32], dst: &mut Vec<f32>) -> Result<()> {
        self.in_accum.extend_from_slice(stereo_in);
        loop {
            let needed = self.resampler.input_frames_next();
            let needed_samples = needed * 2;
            if self.in_accum.len() < needed_samples {
                break;
            }
            self.process_one_chunk(needed, dst)?;
            self.in_accum.drain(..needed_samples);
        }
        Ok(())
    }

    /// Pads and flushes remaining buffered frames at EOF.
    pub fn finish(&mut self, dst: &mut Vec<f32>) -> Result<()> {
        if self.in_accum.is_empty() {
            return Ok(());
        }
        let needed = self.resampler.input_frames_next();
        let target_samples = needed * 2;
        if self.in_accum.len() < target_samples {
            self.in_accum.resize(target_samples, 0.0);
        }
        self.process_one_chunk(needed, dst)?;
        self.in_accum.clear();
        Ok(())
    }

    fn process_one_chunk(&mut self, in_frames: usize, dst: &mut Vec<f32>) -> Result<()> {
        let out_cap_frames = self.out_buf.len() / 2;
        let in_adapter = InterleavedSlice::new(&self.in_accum[..in_frames * 2], 2, in_frames)
            .map_err(|e| anyhow!("rubato input adapter error: {e}"))?;
        let mut out_adapter = InterleavedSlice::new_mut(&mut self.out_buf[..], 2, out_cap_frames)
            .map_err(|e| anyhow!("rubato output adapter error: {e}"))?;
        let (_, written_frames) = self
            .resampler
            .process_into_buffer(&in_adapter, &mut out_adapter, None)
            .map_err(|e| anyhow!("rubato process failed: {e}"))?;
        let skip = self.delay_remaining.min(written_frames);
        self.delay_remaining -= skip;
        if written_frames > skip {
            dst.extend_from_slice(&self.out_buf[skip * 2..written_frames * 2]);
        }
        Ok(())
    }

    #[allow(dead_code)]
    pub fn input_chunk_frames(&self) -> usize {
        self.in_chunk
    }
}

enum CodecBackend {
    Symphonia {
        decoder: Box<dyn SymphDecoder>,
        sample_buf: Option<SampleBuffer<f32>>,
    },
    Opus {
        decoder: OpusDecoder,
        channels: usize,
        scratch: Vec<f32>,
        pre_skip_remaining: usize,
        initial_pre_skip: usize,
        output_gain: f32,
    },
}

/// Result of decoding one container packet.
pub(crate) enum DecodeStep {
    /// Decoded stereo PCM frames appended to `out` (with optional packet PTS in seconds).
    Decoded(Option<f64>),
    /// End of stream reached (any resampler tail already flushed).
    Eof,
}

/// Unified cross-platform audio decoder combining Symphonia, `rusty-opus`, and `rubato`.
pub(crate) struct UnifiedAudioDecoder {
    format: Box<dyn FormatReader>,
    track_id: u32,
    codec_name: String,
    src_rate: u32,
    src_channels: u16,
    out_rate: u32,
    time_base: Option<TimeBase>,
    duration_ms: Option<u64>,
    backend: CodecBackend,
    resampler: Option<StereoResampler>,
    stereo_scratch: Vec<f32>,
    eof_flushed: bool,
    last_pts_secs: Option<f64>,
}

impl UnifiedAudioDecoder {
    /// Probes and opens any supported container/codec stream from `source`.
    pub fn open(
        source: Box<dyn MediaSource>,
        hint_ext: Option<&str>,
        out_rate: u32,
    ) -> Result<Self> {
        let mss = MediaSourceStream::new(source, Default::default());
        let mut hint = Hint::new();
        if let Some(ext) = hint_ext.map(str::trim).filter(|s| !s.is_empty()) {
            hint.with_extension(ext);
        }

        let probed = symphonia::default::get_probe()
            .format(
                &hint,
                mss,
                &FormatOptions {
                    enable_gapless: true,
                    ..Default::default()
                },
                &MetadataOptions::default(),
            )
            .context("symphonia probe failed")?;
        let format = probed.format;

        let track = format
            .default_track()
            .filter(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            .or_else(|| {
                format
                    .tracks()
                    .iter()
                    .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            })
            .ok_or_else(|| anyhow!("no supported audio track found"))?;

        let track_id = track.id;
        let params: CodecParameters = track.codec_params.clone();
        let time_base = params.time_base;
        let duration_ms = params
            .n_frames
            .zip(time_base)
            .map(|(n, tb)| {
                let t = tb.calc_time(n);
                t.seconds.saturating_mul(1000) + (t.frac * 1000.0).round() as u64
            })
            .filter(|&ms| ms > 0);

        let is_opus = params.codec == CODEC_TYPE_OPUS;
        let (backend, codec_name, src_rate, src_channels) = if is_opus {
            let ch = params.channels.map(|c| c.count().clamp(1, 2)).unwrap_or(2);
            let (pre_skip, output_gain) = params
                .extra_data
                .as_deref()
                .map(parse_opus_header)
                .unwrap_or((0, 1.0));
            let dec = OpusDecoder::new(OPUS_SAMPLE_RATE as i32, ch)
                .map_err(|e| anyhow!("rusty-opus init failed: {e}"))?;
            (
                CodecBackend::Opus {
                    decoder: dec,
                    channels: ch,
                    scratch: vec![0.0f32; OPUS_MAX_FRAME_SIZE * ch],
                    pre_skip_remaining: pre_skip,
                    initial_pre_skip: pre_skip,
                    output_gain,
                },
                "opus".to_string(),
                OPUS_SAMPLE_RATE,
                ch as u16,
            )
        } else {
            let decoder = symphonia::default::get_codecs()
                .make(&params, &DecoderOptions::default())
                .context("symphonia decoder init failed")?;
            let rate = params.sample_rate.unwrap_or(44_100).max(8_000);
            let ch = params.channels.map(|c| c.count() as u16).unwrap_or(2);
            let name = match params.codec {
                CODEC_TYPE_AAC => "aac".to_string(),
                CODEC_TYPE_ALAC => "alac".to_string(),
                CODEC_TYPE_FLAC => "flac".to_string(),
                CODEC_TYPE_MP3 => "mp3".to_string(),
                CODEC_TYPE_VORBIS => "vorbis".to_string(),
                CODEC_TYPE_PCM_S16LE | CODEC_TYPE_PCM_S16BE | CODEC_TYPE_PCM_S24LE
                | CODEC_TYPE_PCM_S24BE | CODEC_TYPE_PCM_S32LE | CODEC_TYPE_PCM_S32BE
                | CODEC_TYPE_PCM_F32LE | CODEC_TYPE_PCM_F32BE | CODEC_TYPE_PCM_F64LE
                | CODEC_TYPE_PCM_F64BE | CODEC_TYPE_PCM_U8 => "pcm".to_string(),
                other => format!("{other:?}").to_ascii_lowercase(),
            };
            (
                CodecBackend::Symphonia {
                    decoder,
                    sample_buf: None,
                },
                name,
                rate,
                ch,
            )
        };

        let target_rate = out_rate.max(8_000);
        let resampler = if src_rate != target_rate {
            Some(StereoResampler::new(src_rate, target_rate)?)
        } else {
            None
        };

        debug!(
            "decoder opened: codec={codec_name} src_rate={src_rate}Hz out_rate={target_rate}Hz ch={src_channels}"
        );
        Ok(Self {
            format,
            track_id,
            codec_name,
            src_rate,
            src_channels,
            out_rate: target_rate,
            time_base,
            duration_ms,
            backend,
            resampler,
            stereo_scratch: Vec::with_capacity(8_192),
            eof_flushed: false,
            last_pts_secs: None,
        })
    }

    pub fn codec_name(&self) -> &str {
        &self.codec_name
    }

    pub fn src_sample_rate(&self) -> u32 {
        self.src_rate
    }

    #[allow(dead_code)]
    pub fn src_channels(&self) -> u16 {
        self.src_channels
    }

    pub fn output_sample_rate(&self) -> u32 {
        self.out_rate
    }

    pub fn duration_ms(&self) -> Option<u64> {
        self.duration_ms
    }

    #[allow(dead_code)]
    pub fn last_pts_secs(&self) -> Option<f64> {
        self.last_pts_secs
    }

    /// Reconfigures the `rubato` resampler if the output hardware sample rate changed.
    pub fn set_output_rate(&mut self, new_out_rate: u32) -> Result<()> {
        let target = new_out_rate.max(8_000);
        if target == self.out_rate {
            return Ok(());
        }
        self.out_rate = target;
        self.resampler = if self.src_rate != target {
            Some(StereoResampler::new(self.src_rate, target)?)
        } else {
            None
        };
        Ok(())
    }

    /// Seeks the underlying container to `target`, returning actual landing time in seconds.
    pub fn seek(&mut self, target: Duration) -> Result<f64> {
        let time = Time::new(target.as_secs(), f64::from(target.subsec_nanos()) / 1e9);
        let seeked = self
            .format
            .seek(
                SeekMode::Accurate,
                SeekTo::Time {
                    time,
                    track_id: Some(self.track_id),
                },
            )
            .context("format seek failed")?;
        self.reset_state()?;
        let actual = self
            .time_base
            .map(|tb| {
                let t = tb.calc_time(seeked.actual_ts);
                t.seconds as f64 + t.frac
            })
            .unwrap_or_else(|| target.as_secs_f64());
        self.last_pts_secs = Some(actual);
        Ok(actual)
    }

    fn reset_state(&mut self) -> Result<()> {
        match &mut self.backend {
            CodecBackend::Symphonia { decoder, .. } => {
                decoder.reset();
            }
            CodecBackend::Opus {
                decoder,
                channels,
                pre_skip_remaining,
                ..
            } => {
                *decoder = OpusDecoder::new(OPUS_SAMPLE_RATE as i32, *channels)
                    .map_err(|e| anyhow!("rusty-opus reset failed: {e}"))?;
                *pre_skip_remaining = 0;
            }
        }
        if let Some(ref mut rs) = self.resampler {
            rs.reset();
        }
        self.eof_flushed = false;
        Ok(())
    }

    #[allow(dead_code)]
    pub fn reset_for_new_source(&mut self) -> Result<()> {
        if let CodecBackend::Opus {
            pre_skip_remaining,
            initial_pre_skip,
            ..
        } = &mut self.backend
        {
            *pre_skip_remaining = *initial_pre_skip;
        }
        self.reset_state()
    }

    /// Reads and decodes the next packet, appending interleaved stereo `f32` frames at `out_rate`.
    pub fn decode_next(&mut self, out_stereo: &mut Vec<f32>) -> Result<DecodeStep> {
        loop {
            let packet = match self.format.next_packet() {
                Ok(pkt) => pkt,
                Err(SymphError::IoError(ref e))
                    if e.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    return self.finish_eof(out_stereo);
                }
                Err(SymphError::ResetRequired) => {
                    self.reset_state()?;
                    continue;
                }
                Err(err) => return Err(err).context("demux next_packet failed"),
            };

            if packet.track_id() != self.track_id {
                continue;
            }
            let pts_secs = self.time_base.map(|tb| {
                let t = tb.calc_time(packet.ts());
                t.seconds as f64 + t.frac
            });
            if pts_secs.is_some() {
                self.last_pts_secs = pts_secs;
            }

            self.stereo_scratch.clear();
            match &mut self.backend {
                CodecBackend::Opus {
                    decoder,
                    channels,
                    scratch,
                    pre_skip_remaining,
                    output_gain,
                    ..
                } => {
                    let ch = *channels;
                    let pkt_bytes = packet.buf();
                    let Some(expected_frames) = opus_packet_samples_48k(pkt_bytes) else {
                        debug!("skipping malformed Opus packet header");
                        continue;
                    };
                    let decoded_frames = match decoder.decode(pkt_bytes, expected_frames, scratch) {
                        Ok(n) => n,
                        Err(e) => {
                            debug!("skipping malformed Opus packet: {e}");
                            continue;
                        }
                    };
                    let skip = (*pre_skip_remaining).min(decoded_frames);
                    *pre_skip_remaining -= skip;
                    let gain = *output_gain;
                    if decoded_frames > skip {
                        if ch == 1 {
                            self.stereo_scratch.reserve((decoded_frames - skip) * 2);
                            for &s in &scratch[skip..decoded_frames] {
                                let v = s * gain;
                                self.stereo_scratch.push(v);
                                self.stereo_scratch.push(v);
                            }
                        } else {
                            self.stereo_scratch.reserve((decoded_frames - skip) * 2);
                            for &s in &scratch[skip * ch..decoded_frames * ch] {
                                self.stereo_scratch.push(s * gain);
                            }
                        }
                    }
                }
                CodecBackend::Symphonia {
                    decoder,
                    sample_buf,
                } => {
                    let audio_ref = match decoder.decode(&packet) {
                        Ok(r) => r,
                        Err(SymphError::DecodeError(msg)) => {
                            debug!("skipping corrupted audio packet: {msg}");
                            continue;
                        }
                        Err(SymphError::IoError(ref e))
                            if e.kind() == std::io::ErrorKind::UnexpectedEof =>
                        {
                            return self.finish_eof(out_stereo);
                        }
                        Err(err) => return Err(err).context("symphonia decode failed"),
                    };
                    let spec = *audio_ref.spec();
                    let ch = spec.channels.count().max(1);
                    let frames = audio_ref.frames();
                    let sb = sample_buf.get_or_insert_with(|| {
                        SampleBuffer::<f32>::new(audio_ref.capacity() as u64, spec)
                    });
                    if sb.capacity() < frames * ch {
                        *sb = SampleBuffer::<f32>::new(audio_ref.capacity() as u64, spec);
                    }
                    sb.copy_interleaved_ref(audio_ref);
                    let samples = sb.samples();
                    match ch {
                        1 => {
                            self.stereo_scratch.reserve(frames * 2);
                            for &s in &samples[..frames] {
                                self.stereo_scratch.push(s);
                                self.stereo_scratch.push(s);
                            }
                        }
                        2 => {
                            self.stereo_scratch
                                .extend_from_slice(&samples[..frames * 2]);
                        }
                        n => {
                            self.stereo_scratch.reserve(frames * 2);
                            for frame in samples[..frames * n].chunks_exact(n) {
                                self.stereo_scratch.push(frame[0]);
                                self.stereo_scratch.push(frame[1]);
                            }
                        }
                    }
                }
            }

            if self.stereo_scratch.is_empty() {
                continue;
            }
            if let Some(ref mut rs) = self.resampler {
                rs.push(&self.stereo_scratch, out_stereo)?;
            } else {
                out_stereo.extend_from_slice(&self.stereo_scratch);
            }
            return Ok(DecodeStep::Decoded(pts_secs));
        }
    }

    fn finish_eof(&mut self, out_stereo: &mut Vec<f32>) -> Result<DecodeStep> {
        if !self.eof_flushed {
            self.eof_flushed = true;
            if let Some(ref mut rs) = self.resampler {
                rs.finish(out_stereo)?;
            }
        }
        Ok(DecodeStep::Eof)
    }
}

/// Decodes a single raw Opus packet (helper used by tests and sanity checks).
#[allow(dead_code)]
pub(crate) fn verify_opus_decode(packet: &[u8], channels: usize) -> Result<Vec<f32>> {
    if !(1..=2).contains(&channels) {
        bail!("unsupported Opus channel count: {channels}");
    }
    let mut dec = OpusDecoder::new(OPUS_SAMPLE_RATE as i32, channels)
        .map_err(|e| anyhow!("rusty-opus init failed: {e}"))?;
    let exact_frames =
        opus_packet_samples_48k(packet).ok_or_else(|| anyhow!("invalid Opus packet TOC header"))?;
    let mut scratch = vec![0.0f32; exact_frames * channels];
    let n = dec
        .decode(packet, exact_frames, &mut scratch)
        .map_err(|e| anyhow!("rusty-opus decode failed: {e}"))?;
    scratch.truncate(n * channels);
    Ok(scratch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusty_opus::{Application, OpusEncoder};
    use std::io::Cursor;

    fn mk_box(fourcc: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + body.len());
        out.extend_from_slice(&((8 + body.len()) as u32).to_be_bytes());
        out.extend_from_slice(fourcc);
        out.extend_from_slice(body);
        out
    }

    fn mk_moov_aac(with_esds: bool) -> Vec<u8> {
        let mut mdhd = vec![0u8; 24];
        mdhd[12..16].copy_from_slice(&44_100u32.to_be_bytes());
        mdhd[16..20].copy_from_slice(&(44_100u32 * 180).to_be_bytes());
        let mut hdlr = vec![0u8; 24];
        hdlr[8..12].copy_from_slice(b"soun");

        let mut mp4a_body = vec![0u8; 28];
        mp4a_body[16..18].copy_from_slice(&2u16.to_be_bytes());
        mp4a_body[24..26].copy_from_slice(&44_100u16.to_be_bytes());
        if with_esds {
            let esds_body: [u8; 28] = [
                0, 0, 0, 0, 0x03, 22, 0x00, 0x01, 0x00, 0x04, 17, 0x40, 0x15, 0, 0, 0, 0, 0, 0, 0,
                0, 0, 0, 0, 0x05, 2, 0x12, 0x10,
            ];
            mp4a_body.extend_from_slice(&mk_box(b"esds", &esds_body));
        }
        let mp4a = mk_box(b"mp4a", &mp4a_body);
        let mut stsd_body = vec![0u8; 8];
        stsd_body[4..8].copy_from_slice(&1u32.to_be_bytes());
        stsd_body.extend_from_slice(&mp4a);
        let stbl = mk_box(b"stbl", &mk_box(b"stsd", &stsd_body));
        let minf = mk_box(b"minf", &stbl);
        let mut mdia_body = mk_box(b"mdhd", &mdhd);
        mdia_body.extend_from_slice(&mk_box(b"hdlr", &hdlr));
        mdia_body.extend_from_slice(&minf);
        let mdia = mk_box(b"mdia", &mdia_body);

        let mut tkhd = vec![0u8; 84];
        tkhd[12..16].copy_from_slice(&2u32.to_be_bytes());
        let mut trak_body = mk_box(b"tkhd", &tkhd);
        trak_body.extend_from_slice(&mdia);
        let trak = mk_box(b"trak", &trak_body);

        let mut trex = vec![0u8; 24];
        trex[4..8].copy_from_slice(&2u32.to_be_bytes());
        trex[12..16].copy_from_slice(&1024u32.to_be_bytes());
        let mvex = mk_box(b"mvex", &mk_box(b"trex", &trex));

        let mut moov_body = trak;
        moov_body.extend_from_slice(&mvex);
        mk_box(b"moov", &moov_body)
    }

    #[test]
    fn parses_esds_audio_specific_config_and_synthesizes_fallback() {
        let moov = mk_moov_aac(true);
        let meta = parse_aac_track(&moov).expect("parse AAC track with esds");
        assert_eq!(meta.sample_rate, 44_100);
        assert_eq!(meta.channels, 2);
        assert_eq!(meta.audio_specific_config, vec![0x12, 0x10]);

        let moov_no_esds = mk_moov_aac(false);
        let fallback = parse_aac_track(&moov_no_esds).expect("parse AAC track without esds");
        assert_eq!(fallback.audio_specific_config, vec![0x12, 0x10]);
        assert_eq!(synthesize_aac_lc_asc(48_000, 2), vec![0x11, 0x90]);
    }

    #[test]
    fn rusty_opus_roundtrip_and_rubato_resample_44100_to_48000() {
        let frame_size = 960usize; // 20 ms at 48 kHz
        let mut enc = OpusEncoder::new(48_000, 2, Application::Audio).expect("OpusEncoder::new");
        let mut pcm_in = vec![0.0f32; frame_size * 2];
        for i in 0..frame_size {
            let s = (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 48_000.0).sin() * 0.4;
            pcm_in[i * 2] = s;
            pcm_in[i * 2 + 1] = s;
        }
        let mut pkt = [0u8; 1500];
        let pkt_len = enc
            .encode(&pcm_in, frame_size, &mut pkt)
            .expect("opus encode");
        let decoded = verify_opus_decode(&pkt[..pkt_len], 2).expect("rusty-opus decode");
        assert_eq!(decoded.len(), frame_size * 2);
        assert!(decoded.iter().all(|s| s.is_finite()));

        // Verify rubato FFT resampler 44.1 kHz -> 48 kHz
        let mut rs = StereoResampler::new(44_100, 48_000).expect("StereoResampler::new");
        let in_frames = 44_100usize;
        let mut src = Vec::with_capacity(in_frames * 2);
        for i in 0..in_frames {
            let s = (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 44_100.0).sin() * 0.5;
            src.push(s);
            src.push(s);
        }
        let mut out = Vec::new();
        rs.push(&src, &mut out).expect("rubato push");
        rs.finish(&mut out).expect("rubato finish");
        let out_frames = out.len() / 2;
        assert!(
            out_frames.abs_diff(48_000) < 1_024,
            "expected ~48000 frames, got {out_frames}"
        );
        assert!(out.iter().all(|s| s.is_finite()));
    }

    fn build_wav_bytes(sample_rate: u32, frames: usize) -> Vec<u8> {
        let data_bytes = (frames * 2 * 2) as u32;
        let mut wav = Vec::with_capacity(44 + data_bytes as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
        wav.extend_from_slice(&2u16.to_le_bytes()); // stereo
        wav.extend_from_slice(&sample_rate.to_le_bytes());
        wav.extend_from_slice(&(sample_rate * 4).to_le_bytes());
        wav.extend_from_slice(&4u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_bytes.to_le_bytes());
        for i in 0..frames {
            let s = (2.0 * std::f32::consts::PI * 440.0 * i as f32 / sample_rate as f32).sin()
                * 12_000.0;
            let v = s as i16;
            wav.extend_from_slice(&v.to_le_bytes());
            wav.extend_from_slice(&v.to_le_bytes());
        }
        wav
    }

    #[test]
    fn symphonia_decodes_wav_and_resamples_to_48k() {
        let wav = build_wav_bytes(44_100, 22_050); // 0.5 s at 44.1 kHz
        let mut dec = UnifiedAudioDecoder::open(Box::new(Cursor::new(wav)), Some("wav"), 48_000)
            .expect("open WAV via Symphonia");
        assert_eq!(dec.src_sample_rate(), 44_100);
        assert_eq!(dec.output_sample_rate(), 48_000);
        let mut pcm = Vec::new();
        loop {
            match dec.decode_next(&mut pcm).expect("decode_next") {
                DecodeStep::Decoded(_) => {}
                DecodeStep::Eof => break,
            }
        }
        let frames = pcm.len() / 2;
        assert!(
            frames.abs_diff(24_000) < 1_024,
            "expected ~24000 resampled frames, got {frames}"
        );
        assert!(pcm.iter().any(|s| s.abs() > 0.1));
    }

    #[test]
    fn one_hour_spliced_fmp4_opens_without_scanning_remote_fragments() {
        use crate::audio::stream_buffer::{ParallelStreamBuffer, RangeMode, SplicedFmp4Source};
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use yourust_source::{
            HttpBytesResponse, HttpResponse, HttpStreamMeta, HttpTransport, SourceError,
        };

        struct CountingHttp {
            requests: AtomicUsize,
            payload: Vec<u8>,
            base_offset: u64,
        }
        impl HttpTransport for CountingHttp {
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
                url: &str,
                _: &[(&str, &str)],
                on_meta: &mut dyn FnMut(&HttpStreamMeta) -> bool,
                on_chunk: &mut dyn FnMut(&[u8]) -> bool,
            ) -> Result<HttpStreamMeta, SourceError> {
                self.requests.fetch_add(1, Ordering::Relaxed);
                let from = url
                    .split_once("range=")
                    .and_then(|(_, r)| r.split('&').next())
                    .and_then(|r| r.split_once('-'))
                    .and_then(|(a, _)| a.parse::<u64>().ok())
                    .unwrap_or(0);
                let meta = HttpStreamMeta {
                    status: 200,
                    ..Default::default()
                };
                if !on_meta(&meta) {
                    return Ok(meta);
                }
                if from == self.base_offset {
                    let _ = on_chunk(&self.payload);
                }
                Ok(meta)
            }
        }

        // Build a valid fMP4 init segment representing a 1-hour (3600s) AAC-LC track.
        let mut ftyp_body = Vec::new();
        ftyp_body.extend_from_slice(b"iso5");
        ftyp_body.extend_from_slice(&0u32.to_be_bytes());
        ftyp_body.extend_from_slice(b"iso5mp41");
        let ftyp = mk_box(b"ftyp", &ftyp_body);

        let mut mdhd = vec![0u8; 24];
        mdhd[12..16].copy_from_slice(&44_100u32.to_be_bytes());
        mdhd[16..20].copy_from_slice(&(44_100u32 * 3_600).to_be_bytes());
        let mut hdlr = vec![0u8; 24];
        hdlr[8..12].copy_from_slice(b"soun");
        let mut mp4a_body = vec![0u8; 28];
        mp4a_body[16..18].copy_from_slice(&2u16.to_be_bytes());
        mp4a_body[24..26].copy_from_slice(&44_100u16.to_be_bytes());
        let esds_body: [u8; 31] = [
            0, 0, 0, 0, // version + flags
            0x03, 25, 0x00, 0x01, 0x00, // ES_Descriptor
            0x04, 17, 0x40, 0x15, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, // DecoderConfigDescriptor
            0x05, 2, 0x12, 0x10, // DecoderSpecificInfo (AAC-LC 44.1 kHz stereo)
            0x06, 1, 0x02, // SLConfigDescriptor
        ];
        mp4a_body.extend_from_slice(&mk_box(b"esds", &esds_body));
        let mp4a = mk_box(b"mp4a", &mp4a_body);
        let mut stsd_body = vec![0u8; 8];
        stsd_body[4..8].copy_from_slice(&1u32.to_be_bytes());
        stsd_body.extend_from_slice(&mp4a);
        let mut stbl_body = mk_box(b"stsd", &stsd_body);
        for empty in [b"stts", b"stsc", b"stsz", b"stco"] {
            let body = if empty == b"stsz" {
                vec![0u8; 12]
            } else {
                vec![0u8; 8]
            };
            stbl_body.extend_from_slice(&mk_box(empty, &body));
        }
        let stbl = mk_box(b"stbl", &stbl_body);
        let mut minf_body = mk_box(b"smhd", &[0u8; 8]);
        minf_body.extend_from_slice(&stbl);
        let minf = mk_box(b"minf", &minf_body);
        let mut mdia_body = mk_box(b"mdhd", &mdhd);
        mdia_body.extend_from_slice(&mk_box(b"hdlr", &hdlr));
        mdia_body.extend_from_slice(&minf);
        let mdia = mk_box(b"mdia", &mdia_body);

        let mut tkhd = vec![0u8; 84];
        tkhd[0..4].copy_from_slice(&[0, 0, 0, 3]);
        tkhd[12..16].copy_from_slice(&1u32.to_be_bytes());
        let mut trak_body = mk_box(b"tkhd", &tkhd);
        trak_body.extend_from_slice(&mdia);
        let trak = mk_box(b"trak", &trak_body);

        let mut mvhd = vec![0u8; 100];
        mvhd[12..16].copy_from_slice(&44_100u32.to_be_bytes());
        mvhd[16..20].copy_from_slice(&(44_100u32 * 3_600).to_be_bytes());
        let mut trex = vec![0u8; 24];
        trex[4..8].copy_from_slice(&1u32.to_be_bytes());
        trex[12..16].copy_from_slice(&1024u32.to_be_bytes());
        let mvex = mk_box(b"mvex", &mk_box(b"trex", &trex));

        let mut moov_body = mk_box(b"mvhd", &mvhd);
        moov_body.extend_from_slice(&trak);
        moov_body.extend_from_slice(&mvex);
        let moov = mk_box(b"moov", &moov_body);

        let mut init = ftyp;
        init.extend_from_slice(&moov);
        let base_offset = 65_536u64;

        // Provide a minimal valid `moof` + `mdat` fragment at `base_offset` so `MediaSourceStream`
        // can fill its read-ahead buffer without returning 403.
        let tfhd = mk_box(b"tfhd", &[0, 0, 0, 0, 0, 0, 0, 1]);
        let tfdt = mk_box(b"tfdt", &[0, 0, 0, 0, 0, 0, 0, 0]);
        let mut trun_body = vec![0u8; 8];
        trun_body[3] = 0x01; // data-offset-present
        trun_body[4..8].copy_from_slice(&0u32.to_be_bytes());
        trun_body.extend_from_slice(&0u32.to_be_bytes());
        let trun = mk_box(b"trun", &trun_body);
        let mut traf_body = tfhd;
        traf_body.extend_from_slice(&tfdt);
        traf_body.extend_from_slice(&trun);
        let mut payload = mk_box(b"moof", &mk_box(b"traf", &traf_body));
        payload.extend_from_slice(&mk_box(b"mdat", &[0u8; 64]));

        let http = Arc::new(CountingHttp {
            requests: AtomicUsize::new(0),
            payload,
            base_offset,
        });
        // Virtual 60 MiB 1-hour track starting immediately after `init + sidx`.
        let buf = ParallelStreamBuffer::open_at(
            "http://127.0.0.1:9/videoplayback?itag=140&clen=62914560".into(),
            "YouRust-Test".into(),
            RangeMode::QueryParam,
            Some(60 * 1024 * 1024),
            base_offset,
            Arc::clone(&http) as Arc<dyn HttpTransport>,
        );
        let spliced = SplicedFmp4Source::new(Arc::from(init), buf, base_offset);
        let dec = UnifiedAudioDecoder::open(Box::new(spliced), Some("mp4"), 48_000)
            .expect("1-hour fMP4 init should open via Symphonia without scanning fragments");
        assert_eq!(dec.codec_name(), "aac");
        assert_eq!(dec.src_sample_rate(), 44_100);
        let fetched = http.requests.load(Ordering::Relaxed);
        assert!(
            fetched <= 6,
            "expected only initial prefetch block(s), not full 60 MiB scan; got {fetched} requests"
        );
    }
}
