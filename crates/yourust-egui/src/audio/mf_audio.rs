//! Native Windows Media Foundation AAC-LC decoder (`CLSID_CMSAACDecMFT`) and MP4 audio track parser.

use std::mem::{ManuallyDrop, size_of};
use std::ptr;

use anyhow::{Context, Result, bail};
use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::Media::MediaFoundation::{
    IMFMediaType, IMFSample, IMFTransform, MF_E_NOTACCEPTING, MF_E_TRANSFORM_NEED_MORE_INPUT,
    MF_E_TRANSFORM_STREAM_CHANGE, MF_MT_AAC_PAYLOAD_TYPE, MF_MT_AUDIO_BITS_PER_SAMPLE,
    MF_MT_AUDIO_CHANNEL_MASK, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND,
    MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_MT_USER_DATA, MF_VERSION, MFAudioFormat_AAC,
    MFAudioFormat_Float, MFAudioFormat_PCM, MFCreateMediaType, MFCreateMemoryBuffer,
    MFCreateSample, MFMediaType_Audio, MFSTARTUP_LITE, MFShutdown, MFStartup,
    MFT_MESSAGE_COMMAND_DRAIN, MFT_MESSAGE_COMMAND_FLUSH, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
    MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_OUTPUT_DATA_BUFFER,
    MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::core::GUID;

use crate::video::{be32, be64, boxes, find};

/// `CLSID_CMSAACDecMFT` (`{32d186a7-218f-4c75-8876-dd77273a8999}`).
const CLSID_CMSAAC_DEC_MFT: GUID = GUID::from_u128(0x32d186a7_218f_4c75_8876_dd77273a8999);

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

/// Parses an ISO 14496-1 descriptor variable-length size field.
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

/// Walks ISO 14496-1 `esds` descriptors to extract tag `0x05` (`DecoderSpecificInfo` / ASC).
fn parse_esds_asc(esds_body: &[u8]) -> Option<Vec<u8>> {
    // FullBox header: version(1) + flags(3).
    let mut pos = 4usize;
    while pos < esds_body.len() {
        let tag = *esds_body.get(pos)?;
        pos += 1;
        let len = read_desc_len(esds_body, &mut pos)?;
        let end = pos.saturating_add(len).min(esds_body.len());
        match tag {
            0x03 => {
                // ES_Descriptor: ES_ID(2) + flags(1)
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
                // DecoderConfigDescriptor: 13 fixed bytes before sub-descriptors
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

/// Parses AAC track metadata from an MP4 `moov` box (either raw box body or full `moov` box / init slice).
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
        // stsd body: version(1)+flags(3)+entry_count(4), then first SampleEntry box header(8)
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

        // Find `esds` child box inside `mp4a` body (usually starts at offset 28, or inside `wave` for QTFF)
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

#[derive(Copy, Clone, Eq, PartialEq)]
enum OutSampleFormat {
    Float32,
    Pcm16,
}

/// Native Windows Media Foundation AAC-LC decoder (`CLSID_CMSAACDecMFT`) outputting interleaved `f32` PCM.
pub(crate) struct MfAacDecoder {
    mft: Option<IMFTransform>,
    output_sample_rate: u32,
    output_channels: u16,
    output_format: OutSampleFormat,
    mft_provides_samples: bool,
    out_buf_size: u32,
    reusable_out_sample: Option<IMFSample>,
    mf_started: bool,
    com_initialized: bool,
}

impl MfAacDecoder {
    /// Creates and initializes a Windows Media Foundation AAC decoder for raw AAC-LC frames.
    pub fn new(sample_rate: u32, channels: u16, audio_specific_config: &[u8]) -> Result<Self> {
        let hr_com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let com_initialized = if hr_com.is_ok() {
            true
        } else if hr_com == RPC_E_CHANGED_MODE {
            false
        } else {
            hr_com.ok().context("CoInitializeEx failed")?;
            true
        };

        let mf_res = unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) };
        if let Err(err) = mf_res {
            if com_initialized {
                unsafe { CoUninitialize() };
            }
            return Err(err).context("MFStartup failed");
        }

        let init = (|| -> Result<Self> {
            let mft: IMFTransform =
                unsafe { CoCreateInstance(&CLSID_CMSAAC_DEC_MFT, None, CLSCTX_INPROC_SERVER) }
                    .context("CoCreateInstance(CMSAACDecMFT) failed")?;

            let rate = sample_rate.max(8_000);
            let ch = channels.clamp(1, 8);
            let asc = if audio_specific_config.is_empty() {
                synthesize_aac_lc_asc(rate, ch)
            } else {
                audio_specific_config.to_vec()
            };

            // Microsoft HEAACWAVEINFO trailing fields (12 bytes) + AudioSpecificConfig
            let mut user_data = Vec::with_capacity(12 + asc.len());
            user_data.extend_from_slice(&0u16.to_le_bytes()); // wPayloadType = 0 (raw AAC)
            user_data.extend_from_slice(&0x00FEu16.to_le_bytes()); // wAudioProfileLevelIndication
            user_data.extend_from_slice(&0u16.to_le_bytes()); // wStructType = 0
            user_data.extend_from_slice(&0u16.to_le_bytes()); // wReserved1
            user_data.extend_from_slice(&0u32.to_le_bytes()); // dwReserved2
            user_data.extend_from_slice(&asc);

            let in_type = unsafe { MFCreateMediaType() }.context("MFCreateMediaType failed")?;
            unsafe {
                in_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                in_type.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
                in_type.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                in_type.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, rate)?;
                in_type.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, u32::from(ch))?;
                if ch == 1 {
                    in_type.SetUINT32(&MF_MT_AUDIO_CHANNEL_MASK, 4)?;
                } else if ch == 2 {
                    in_type.SetUINT32(&MF_MT_AUDIO_CHANNEL_MASK, 3)?;
                }
                in_type.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?;
                in_type.SetBlob(&MF_MT_USER_DATA, &user_data)?;
                mft.SetInputType(0, &in_type, 0)
                    .context("CMSAACDecMFT SetInputType failed")?;
            }

            let mut dec = Self {
                mft: Some(mft),
                output_sample_rate: rate,
                output_channels: ch,
                output_format: OutSampleFormat::Float32,
                mft_provides_samples: false,
                out_buf_size: 65_536,
                reusable_out_sample: None,
                mf_started: true,
                com_initialized,
            };
            dec.configure_output_type()?;
            if let Some(mft) = &dec.mft {
                unsafe {
                    let _ = mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0);
                    let _ = mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);
                }
            }
            Ok(dec)
        })();

        if init.is_err() {
            unsafe {
                let _ = MFShutdown();
            }
            if com_initialized {
                unsafe { CoUninitialize() };
            }
        }
        init
    }

    pub fn output_sample_rate(&self) -> u32 {
        self.output_sample_rate
    }

    pub fn output_channels(&self) -> u16 {
        self.output_channels
    }

    fn configure_output_type(&mut self) -> Result<()> {
        let mft = self.mft.as_ref().context("CMSAACDecMFT closed")?;
        let mut chosen_float: Option<IMFMediaType> = None;
        let mut chosen_pcm16: Option<IMFMediaType> = None;

        for idx in 0..32 {
            let Ok(mt) = (unsafe { mft.GetOutputAvailableType(0, idx) }) else {
                break;
            };
            let Ok(sub) = (unsafe { mt.GetGUID(&MF_MT_SUBTYPE) }) else {
                continue;
            };
            if sub == MFAudioFormat_Float && chosen_float.is_none() {
                chosen_float = Some(mt);
                break;
            } else if sub == MFAudioFormat_PCM && chosen_pcm16.is_none() {
                chosen_pcm16 = Some(mt);
            }
        }

        let (out_type, fmt) = if let Some(mt) = chosen_float {
            (mt, OutSampleFormat::Float32)
        } else if let Some(mt) = chosen_pcm16 {
            (mt, OutSampleFormat::Pcm16)
        } else {
            bail!("CMSAACDecMFT offers neither Float32 nor PCM16 output");
        };

        unsafe {
            mft.SetOutputType(0, &out_type, 0)
                .context("CMSAACDecMFT SetOutputType failed")?;
        }
        self.output_format = fmt;
        if let Ok(rate) = unsafe { out_type.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND) } {
            if rate > 0 {
                self.output_sample_rate = rate;
            }
        }
        if let Ok(ch) = unsafe { out_type.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS) } {
            if let Ok(ch16) = u16::try_from(ch) {
                if ch16 > 0 {
                    self.output_channels = ch16;
                }
            }
        }
        if let Ok(info) = unsafe { mft.GetOutputStreamInfo(0) } {
            self.mft_provides_samples = (info.dwFlags
                & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0)
                    as u32)
                != 0;
            self.out_buf_size = info.cbSize.max(65_536);
        }
        self.reusable_out_sample = None;
        Ok(())
    }

    /// Feeds one raw AAC-LC access unit from MP4 `mdat` and appends decoded interleaved `f32` samples.
    pub fn decode(&mut self, aac_frame: &[u8], out: &mut Vec<f32>) -> Result<()> {
        if aac_frame.is_empty() {
            return Ok(());
        }
        let mft = self.mft.clone().context("CMSAACDecMFT closed")?;
        let mf_buf = unsafe { MFCreateMemoryBuffer(aac_frame.len() as u32) }
            .context("MFCreateMemoryBuffer")?;
        unsafe {
            let mut dst = ptr::null_mut();
            mf_buf.Lock(&mut dst, None, None)?;
            ptr::copy_nonoverlapping(aac_frame.as_ptr(), dst, aac_frame.len());
            mf_buf.Unlock()?;
            mf_buf.SetCurrentLength(aac_frame.len() as u32)?;
        }
        let sample = unsafe { MFCreateSample() }.context("MFCreateSample")?;
        unsafe { sample.AddBuffer(&mf_buf)? };

        let res = unsafe { mft.ProcessInput(0, &sample, 0) };
        if let Err(err) = res {
            if err.code() == MF_E_NOTACCEPTING {
                self.drain_outputs(out)?;
                unsafe { mft.ProcessInput(0, &sample, 0) }
                    .context("CMSAACDecMFT ProcessInput after drain")?;
            } else {
                return Err(err).context("CMSAACDecMFT ProcessInput failed");
            }
        }
        self.drain_outputs(out)
    }

    /// Flushes internal AAC decoder overlap buffers on seek or stream reset.
    pub fn flush(&mut self) {
        if let Some(mft) = &self.mft {
            unsafe {
                let _ = mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
                let _ = mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);
            }
        }
    }

    /// Drains any buffered trailing AAC samples at end-of-stream.
    pub fn drain_end(&mut self, out: &mut Vec<f32>) -> Result<()> {
        if let Some(mft) = &self.mft {
            unsafe {
                let _ = mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0);
            }
        }
        self.drain_outputs(out)
    }

    fn drain_outputs(&mut self, out: &mut Vec<f32>) -> Result<()> {
        let mft = self.mft.clone().context("CMSAACDecMFT closed")?;
        loop {
            let supplied = if self.mft_provides_samples {
                None
            } else {
                if self.reusable_out_sample.is_none() {
                    let s = unsafe { MFCreateSample() }.context("MFCreateSample out")?;
                    let b = unsafe { MFCreateMemoryBuffer(self.out_buf_size.max(65_536)) }
                        .context("MFCreateMemoryBuffer out")?;
                    unsafe { s.AddBuffer(&b)? };
                    self.reusable_out_sample = Some(s);
                }
                if let Some(ref s) = self.reusable_out_sample {
                    if let Ok(b) = unsafe { s.GetBufferByIndex(0) } {
                        let _ = unsafe { b.SetCurrentLength(0) };
                    }
                }
                self.reusable_out_sample.clone()
            };

            let mut out_buf = [MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: ManuallyDrop::new(supplied),
                dwStatus: 0,
                pEvents: ManuallyDrop::new(None),
            }];
            let mut status: u32 = 0;
            let res = unsafe { mft.ProcessOutput(0, &mut out_buf, &mut status) };

            let out_sample = unsafe { ManuallyDrop::take(&mut out_buf[0].pSample) };
            let _events = unsafe { ManuallyDrop::take(&mut out_buf[0].pEvents) };

            match res {
                Ok(()) => {
                    if let Some(sample) = out_sample {
                        let buf = unsafe { sample.ConvertToContiguousBuffer() }
                            .context("ConvertToContiguousBuffer")?;
                        unsafe {
                            let mut ptr_buf = ptr::null_mut();
                            let mut cur_len: u32 = 0;
                            buf.Lock(&mut ptr_buf, None, Some(&mut cur_len))?;
                            if !ptr_buf.is_null() && cur_len > 0 {
                                let raw = std::slice::from_raw_parts(ptr_buf, cur_len as usize);
                                match self.output_format {
                                    OutSampleFormat::Float32 => {
                                        for chunk in raw.chunks_exact(size_of::<f32>()) {
                                            out.push(f32::from_le_bytes([
                                                chunk[0], chunk[1], chunk[2], chunk[3],
                                            ]));
                                        }
                                    }
                                    OutSampleFormat::Pcm16 => {
                                        for chunk in raw.chunks_exact(size_of::<i16>()) {
                                            let s = i16::from_le_bytes([chunk[0], chunk[1]]);
                                            out.push(f32::from(s) / 32_768.0);
                                        }
                                    }
                                }
                            }
                            let _ = buf.Unlock();
                        }
                    }
                }
                Err(err) if err.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    self.configure_output_type()?;
                }
                Err(err) if err.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => {
                    break;
                }
                Err(err) => {
                    return Err(err).context("CMSAACDecMFT ProcessOutput failed");
                }
            }
        }
        Ok(())
    }
}

impl Drop for MfAacDecoder {
    fn drop(&mut self) {
        self.reusable_out_sample = None;
        self.mft = None;
        if self.mf_started {
            unsafe {
                let _ = MFShutdown();
            }
        }
        if self.com_initialized {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            // Minimal esds fullbox + ES_Descriptor(0x03) -> DecoderConfig(0x04) -> DecoderSpecificInfo(0x05, 0x12 0x10)
            let esds_body: [u8; 28] = [
                0, 0, 0, 0, // fullbox version/flags
                0x03, 22, 0x00, 0x01, 0x00, // ES_Descriptor
                0x04, 17, 0x40, 0x15, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, // DecoderConfig
                0x05, 2, 0x12, 0x10, // DecoderSpecificInfo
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
        let meta = parse_aac_track(&moov).expect("should parse AAC track with esds");
        assert_eq!(meta.sample_rate, 44_100);
        assert_eq!(meta.channels, 2);
        assert_eq!(meta.timescale, 44_100);
        assert_eq!(meta.default_duration, 1024);
        assert_eq!(meta.audio_specific_config, vec![0x12, 0x10]);
        assert!((meta.duration_secs.unwrap_or(0.0) - 180.0).abs() < 0.01);

        let moov_no_esds = mk_moov_aac(false);
        let fallback_meta =
            parse_aac_track(&moov_no_esds).expect("should parse AAC track without esds");
        assert_eq!(fallback_meta.audio_specific_config, vec![0x12, 0x10]);
        assert_eq!(synthesize_aac_lc_asc(48_000, 2), vec![0x11, 0x90]);
    }

    #[test]
    fn mf_aac_decoder_decodes_raw_aac_lc_frame_to_f32_pcm() {
        let mut dec = MfAacDecoder::new(44_100, 2, &[0x12, 0x10])
            .expect("CMSAACDecMFT should initialize on Windows");
        // Valid ISO 14496-3 raw AAC-LC stereo silence frame (ID_CPE zeroed)
        const SILENT_AAC_LC_STEREO: [u8; 6] = [0x21, 0x10, 0x04, 0x60, 0x8c, 0x1c];
        let mut pcm = Vec::new();
        for _ in 0..3 {
            dec.decode(&SILENT_AAC_LC_STEREO, &mut pcm)
                .expect("decode AAC frame");
        }
        dec.drain_end(&mut pcm).expect("drain trailing AAC samples");
        assert_eq!(dec.output_channels(), 2);
        assert!(dec.output_sample_rate() >= 44_100);
        assert!(
            pcm.len() >= 2048,
            "expected decoded PCM frames, got {} samples",
            pcm.len()
        );
        assert!(pcm.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
    }
}
