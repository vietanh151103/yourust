//! Native Windows Media Foundation H.264 decoder (`CLSID_CMSH264DecoderMFT`).

use std::mem::{ManuallyDrop, size_of};
use std::ptr;

use anyhow::{Context, Result, bail};
use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, SIZE};
use windows::Win32::Media::MediaFoundation::{
    IMFMediaType, IMFSample, IMFTransform, MF_E_NOTACCEPTING, MF_E_TRANSFORM_NEED_MORE_INPUT,
    MF_E_TRANSFORM_STREAM_CHANGE, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE,
    MF_MT_MAJOR_TYPE, MF_MT_MINIMUM_DISPLAY_APERTURE, MF_MT_SUBTYPE, MF_VERSION, MFCreateMediaType,
    MFCreateMemoryBuffer, MFCreateSample, MFMediaType_Video, MFSTARTUP_LITE, MFShutdown, MFStartup,
    MFT_MESSAGE_COMMAND_DRAIN, MFT_MESSAGE_COMMAND_FLUSH, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
    MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_OUTPUT_DATA_BUFFER,
    MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MFVideoFormat_H264,
    MFVideoFormat_I420, MFVideoFormat_NV12,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::core::GUID;

const CLSID_CMSH264_DECODER_MFT: GUID = GUID::from_u128(0x62ce7e72_4c71_4d20_b15d_452831a87d9d);
const MF_VIDEO_INTERLACE_PROGRESSIVE: u32 = 2;

pub(super) struct DecodedYuvRef<'a> {
    pub coded_h: usize,
    pub crop_x: usize,
    pub crop_y: usize,
    pub vis_w: usize,
    pub vis_h: usize,
    pub stride: usize,
    pub is_i420: bool,
    pub data: &'a [u8],
}

pub(super) struct MfH264Decoder {
    params: Vec<u8>,
    need_params: bool,
    mft: Option<IMFTransform>,
    coded_w: usize,
    coded_h: usize,
    crop_x: usize,
    crop_y: usize,
    vis_w: usize,
    vis_h: usize,
    stride: usize,
    is_i420: bool,
    mft_provides_samples: bool,
    out_buf_size: u32,
    reusable_out_sample: Option<IMFSample>,
    mf_started: bool,
    com_initialized: bool,
}

impl MfH264Decoder {
    pub fn new(params: Vec<u8>, hint_w: u32, hint_h: u32) -> Result<Self> {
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
                unsafe { CoCreateInstance(&CLSID_CMSH264_DECODER_MFT, None, CLSCTX_INPROC_SERVER) }
                    .context("CoCreateInstance(CMSH264DecoderMFT) failed")?;

            let in_type = unsafe { MFCreateMediaType() }.context("MFCreateMediaType failed")?;
            unsafe {
                in_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                in_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
                in_type.SetUINT32(&MF_MT_INTERLACE_MODE, MF_VIDEO_INTERLACE_PROGRESSIVE)?;
                if hint_w > 0 && hint_h > 0 {
                    let packed = (u64::from(hint_w) << 32) | u64::from(hint_h);
                    in_type.SetUINT64(&MF_MT_FRAME_SIZE, packed)?;
                }
                mft.SetInputType(0, &in_type, 0)
                    .context("CMSH264DecoderMFT SetInputType failed")?;
            }

            let mut dec = Self {
                params,
                need_params: true,
                mft: Some(mft),
                coded_w: hint_w as usize,
                coded_h: hint_h as usize,
                crop_x: 0,
                crop_y: 0,
                vis_w: hint_w as usize,
                vis_h: hint_h as usize,
                stride: hint_w as usize,
                is_i420: false,
                mft_provides_samples: false,
                out_buf_size: 0,
                reusable_out_sample: None,
                mf_started: true,
                com_initialized,
            };
            dec.configure_output_type()?;

            if let Some(ref mft) = dec.mft {
                unsafe {
                    mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
                    mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
                }
            }
            Ok(dec)
        })();

        match init {
            Ok(dec) => Ok(dec),
            Err(err) => {
                unsafe {
                    let _ = MFShutdown();
                    if com_initialized {
                        CoUninitialize();
                    }
                }
                Err(err)
            }
        }
    }

    pub fn flush(&mut self) -> Result<()> {
        if let Some(ref mft) = self.mft {
            unsafe {
                mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0)
                    .context("MFT flush failed")?;
            }
        }
        self.need_params = true;
        Ok(())
    }

    pub fn decode(
        &mut self,
        annex_b_sample: &[u8],
        pts_secs: f64,
        on_frame: &mut impl FnMut(&DecodedYuvRef<'_>),
    ) -> Result<()> {
        if annex_b_sample.is_empty() {
            return Ok(());
        }
        let prepend = if self.need_params && !self.params.is_empty() {
            self.params.as_slice()
        } else {
            &[]
        };
        let total_len = prepend.len() + annex_b_sample.len();
        let buffer =
            unsafe { MFCreateMemoryBuffer(total_len as u32) }.context("MFCreateMemoryBuffer")?;
        unsafe {
            let mut ptr_buf = ptr::null_mut();
            buffer.Lock(&mut ptr_buf, None, None)?;
            let slice = std::slice::from_raw_parts_mut(ptr_buf, total_len);
            if !prepend.is_empty() {
                slice[..prepend.len()].copy_from_slice(prepend);
            }
            slice[prepend.len()..].copy_from_slice(annex_b_sample);
            buffer.Unlock()?;
            buffer.SetCurrentLength(total_len as u32)?;
        }

        let sample = unsafe { MFCreateSample() }.context("MFCreateSample")?;
        unsafe {
            sample.AddBuffer(&buffer)?;
            let hns = (pts_secs.max(0.0) * 10_000_000.0).round() as i64;
            sample.SetSampleTime(hns)?;
        }

        let mft = self.mft.as_ref().context("MFT missing")?.clone();
        let first_try = unsafe { mft.ProcessInput(0, &sample, 0) };
        if let Err(err) = first_try {
            if err.code() == MF_E_NOTACCEPTING {
                self.drain_output(on_frame)?;
                unsafe { mft.ProcessInput(0, &sample, 0) }
                    .context("CMSH264DecoderMFT ProcessInput after drain")?;
            } else {
                return Err(err).context("CMSH264DecoderMFT ProcessInput failed");
            }
        }
        self.need_params = false;
        self.drain_output(on_frame)
    }

    #[allow(dead_code)]
    pub fn drain_all(&mut self, on_frame: &mut impl FnMut(&DecodedYuvRef<'_>)) -> Result<()> {
        if let Some(ref mft) = self.mft {
            unsafe {
                mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)
                    .context("MFT drain failed")?;
            }
        }
        self.drain_output(on_frame)
    }

    fn configure_output_type(&mut self) -> Result<()> {
        let mft = self.mft.as_ref().context("MFT missing")?.clone();
        let mut chosen_i420: Option<IMFMediaType> = None;
        let mut chosen_nv12: Option<IMFMediaType> = None;

        for idx in 0..32u32 {
            let Ok(mt) = (unsafe { mft.GetOutputAvailableType(0, idx) }) else {
                break;
            };
            let Ok(sub) = (unsafe { mt.GetGUID(&MF_MT_SUBTYPE) }) else {
                continue;
            };
            if sub == MFVideoFormat_NV12 && chosen_nv12.is_none() {
                chosen_nv12 = Some(mt);
                break;
            } else if sub == MFVideoFormat_I420 && chosen_i420.is_none() {
                chosen_i420 = Some(mt);
            }
        }

        let (selected, is_i420) = if let Some(nv12) = chosen_nv12 {
            (nv12, false)
        } else if let Some(i420) = chosen_i420 {
            (i420, true)
        } else {
            bail!("CMSH264DecoderMFT offers neither NV12 nor I420 output");
        };

        unsafe {
            mft.SetOutputType(0, &selected, 0)
                .context("CMSH264DecoderMFT SetOutputType failed")?;
        }
        let current = unsafe { mft.GetOutputCurrentType(0) }.unwrap_or(selected);
        let packed_size = unsafe { current.GetUINT64(&MF_MT_FRAME_SIZE) }.unwrap_or(0);
        let cw = ((packed_size >> 32) as u32) as usize;
        let ch = ((packed_size & 0xffff_ffff) as u32) as usize;
        let raw_stride = unsafe { current.GetUINT32(&MF_MT_DEFAULT_STRIDE) }
            .map(|v| (v as i32).unsigned_abs() as usize)
            .unwrap_or(cw);

        let (crop_x, crop_y, vis_w, vis_h) = read_aperture(&current, cw, ch);

        let info = unsafe { mft.GetOutputStreamInfo(0) }.context("GetOutputStreamInfo failed")?;
        self.mft_provides_samples = (info.dwFlags
            & ((MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0)
                as u32))
            != 0;
        let stride = raw_stride.max(cw).max(1);
        let aligned_h = (ch.max(1) + 15) & !15;
        let min_buf = ((stride * aligned_h * 3) / 2).max(info.cbSize as usize);
        self.out_buf_size = min_buf as u32;
        self.reusable_out_sample = None;

        self.coded_w = cw;
        self.coded_h = ch;
        self.crop_x = crop_x;
        self.crop_y = crop_y;
        self.vis_w = vis_w;
        self.vis_h = vis_h;
        self.stride = stride;
        self.is_i420 = is_i420;
        Ok(())
    }

    fn acquire_output_sample(&mut self) -> Result<IMFSample> {
        if let Some(sample) = self.reusable_out_sample.as_ref()
            && let Ok(buf) = unsafe { sample.ConvertToContiguousBuffer() }
            && unsafe { buf.SetCurrentLength(0) }.is_ok()
        {
            return Ok(sample.clone());
        }
        let buf = unsafe { MFCreateMemoryBuffer(self.out_buf_size.max(4096)) }
            .context("MFCreateMemoryBuffer(output)")?;
        let sample = unsafe { MFCreateSample() }.context("MFCreateSample(output)")?;
        unsafe {
            sample.AddBuffer(&buf)?;
        }
        self.reusable_out_sample = Some(sample.clone());
        Ok(sample)
    }

    fn drain_output(&mut self, on_frame: &mut impl FnMut(&DecodedYuvRef<'_>)) -> Result<()> {
        let mft = self.mft.as_ref().context("MFT missing")?.clone();
        loop {
            let supplied = if self.mft_provides_samples {
                None
            } else {
                Some(self.acquire_output_sample()?)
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
                            if !ptr_buf.is_null()
                                && self.coded_w > 0
                                && self.coded_h > 0
                                && (cur_len as usize) >= self.stride * self.coded_h * 3 / 2
                            {
                                let data = std::slice::from_raw_parts(ptr_buf, cur_len as usize);
                                let frame = DecodedYuvRef {
                                    coded_h: self.coded_h,
                                    crop_x: self.crop_x,
                                    crop_y: self.crop_y,
                                    vis_w: self.vis_w,
                                    vis_h: self.vis_h,
                                    stride: self.stride,
                                    is_i420: self.is_i420,
                                    data,
                                };
                                on_frame(&frame);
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
                    return Err(err).context("CMSH264DecoderMFT ProcessOutput failed");
                }
            }
        }
        Ok(())
    }
}

impl Drop for MfH264Decoder {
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

#[repr(C)]
#[derive(Copy, Clone)]
struct RawOffset {
    fract: u16,
    value: i16,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct RawVideoArea {
    offset_x: RawOffset,
    offset_y: RawOffset,
    area: SIZE,
}

fn read_aperture(
    mt: &IMFMediaType,
    coded_w: usize,
    coded_h: usize,
) -> (usize, usize, usize, usize) {
    let mut raw = [0u8; size_of::<RawVideoArea>()];
    let mut actual: u32 = 0;
    if unsafe { mt.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, &mut raw, Some(&mut actual)) }.is_ok()
        && actual as usize == size_of::<RawVideoArea>()
    {
        let area = unsafe { ptr::read_unaligned(raw.as_ptr().cast::<RawVideoArea>()) };
        let cx = area.offset_x.value.max(0) as usize;
        let cy = area.offset_y.value.max(0) as usize;
        let vw = area.area.cx.max(0) as usize;
        let vh = area.area.cy.max(0) as usize;
        if vw > 0 && vh > 0 && cx + vw <= coded_w && cy + vh <= coded_h {
            return (cx, cy, vw, vh);
        }
    }
    (0, 0, coded_w, coded_h)
}
