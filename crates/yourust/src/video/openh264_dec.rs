//! Cross-platform H.264 decoder powered by Cisco OpenH264 (`openh264` crate).

use anyhow::{Context, Result};
use openh264::OpenH264API;
use openh264::decoder::{DecodedYUV, Decoder, DecoderConfig, Flush};
use openh264::formats::YUVSource;

/// Borrowed planar I420 frame emitted by [`OpenH264Decoder`].
pub(super) struct OpenH264Frame<'a> {
    pub y: &'a [u8],
    pub u: &'a [u8],
    pub v: &'a [u8],
    pub strides: (usize, usize, usize),
    pub size: (usize, usize),
}

impl<'a> From<&'a DecodedYUV<'_>> for OpenH264Frame<'a> {
    fn from(yuv: &'a DecodedYUV<'_>) -> Self {
        Self {
            y: yuv.y(),
            u: yuv.u(),
            v: yuv.v(),
            strides: yuv.strides(),
            size: yuv.dimensions(),
        }
    }
}

/// Cross-platform H.264 decoder wrapping `openh264::decoder::Decoder`.
///
/// Configured with `Flush::NoFlush` so DPB reordering handles B-frames cleanly across all platforms.
pub(super) struct OpenH264Decoder {
    params: Vec<u8>,
    need_params: bool,
    decoder: Decoder,
    scratch: Vec<u8>,
}

impl OpenH264Decoder {
    pub fn new(params: Vec<u8>) -> Result<Self> {
        let decoder = Self::build_decoder()?;
        Ok(Self {
            params,
            need_params: true,
            decoder,
            scratch: Vec::with_capacity(64 * 1024),
        })
    }

    fn build_decoder() -> Result<Decoder> {
        let api = OpenH264API::from_source();
        let cfg = DecoderConfig::new().flush_after_decode(Flush::NoFlush);
        Decoder::with_api_config(api, cfg).context("OpenH264 decoder init failed")
    }

    pub fn flush(&mut self) -> Result<()> {
        self.decoder = Self::build_decoder()?;
        self.need_params = true;
        Ok(())
    }

    pub fn decode(
        &mut self,
        annex_b_sample: &[u8],
        on_frame: &mut impl FnMut(&OpenH264Frame<'_>),
    ) -> Result<()> {
        if annex_b_sample.is_empty() {
            return Ok(());
        }
        let data = if self.need_params && !self.params.is_empty() {
            self.scratch.clear();
            self.scratch
                .reserve(self.params.len() + annex_b_sample.len());
            self.scratch.extend_from_slice(&self.params);
            self.scratch.extend_from_slice(annex_b_sample);
            self.scratch.as_slice()
        } else {
            annex_b_sample
        };
        let maybe_yuv = self
            .decoder
            .decode(data)
            .context("OpenH264 decode failed")?;
        self.need_params = false;
        if let Some(yuv) = maybe_yuv {
            let frame = OpenH264Frame::from(&yuv);
            on_frame(&frame);
        }
        Ok(())
    }

    pub fn drain_all(&mut self, on_frame: &mut impl FnMut(&OpenH264Frame<'_>)) -> Result<()> {
        let remaining = self
            .decoder
            .flush_remaining()
            .context("OpenH264 flush_remaining failed")?;
        for yuv in &remaining {
            let frame = OpenH264Frame::from(yuv);
            on_frame(&frame);
        }
        Ok(())
    }
}
