//! Real-time stereo speed and pitch processor (WSOLA time-stretching + cubic Hermite resampling).

use std::collections::VecDeque;
use std::f32::consts::PI;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

pub const MIN_SPEED: f32 = 0.5;
pub const MAX_SPEED: f32 = 2.0;
pub const MAX_SEMITONES: i32 = 12;

/// Atomic playback speed and pitch controls shared between UI and audio output thread.
pub struct Speed {
    bits: AtomicU32,
    keep_pitch: AtomicBool,
    pitch: AtomicU32,
}

impl Default for Speed {
    fn default() -> Self {
        Self {
            bits: AtomicU32::new(1f32.to_bits()),
            keep_pitch: AtomicBool::new(true),
            pitch: AtomicU32::new(1f32.to_bits()),
        }
    }
}

pub fn pitch_ratio(semitones: i32) -> f32 {
    2f64.powf(semitones.clamp(-MAX_SEMITONES, MAX_SEMITONES) as f64 / 12.0) as f32
}

pub fn lowest_semitones(speed: f32, keep_pitch: bool) -> i32 {
    if !keep_pitch {
        return -MAX_SEMITONES;
    }
    let lowest = (12.0 * (speed / MAX_SPEED).log2() - 0.05).ceil() as i32;
    lowest.clamp(-MAX_SEMITONES, 0)
}

impl Speed {
    pub fn set(&self, speed: f32) {
        let speed = (speed.clamp(MIN_SPEED, MAX_SPEED) * 1000.0).round() / 1000.0;
        self.bits.store(speed.to_bits(), Ordering::Relaxed);
    }

    pub fn get(&self) -> f32 {
        f32::from_bits(self.bits.load(Ordering::Relaxed))
    }

    pub fn set_keep_pitch(&self, on: bool) {
        self.keep_pitch.store(on, Ordering::Relaxed);
    }

    pub fn keeps_pitch(&self) -> bool {
        self.keep_pitch.load(Ordering::Relaxed)
    }

    pub fn set_pitch(&self, semitones: i32) {
        self.pitch
            .store(pitch_ratio(semitones).to_bits(), Ordering::Relaxed);
    }

    pub fn pitch(&self) -> f32 {
        f32::from_bits(self.pitch.load(Ordering::Relaxed))
    }
}

#[inline]
fn hermite(p0: f32, p1: f32, p2: f32, p3: f32, t: f32) -> f32 {
    let c0 = p1;
    let c1 = 0.5 * (p2 - p0);
    let c2 = p0 - 2.5 * p1 + 2.0 * p2 - 0.5 * p3;
    let c3 = 0.5 * (p3 - p0) + 1.5 * (p1 - p2);
    ((c3 * t + c2) * t + c1) * t + c0
}

/// Real-time stereo tempo/pitch processor with zero steady-state allocations.
///
/// - At `speed == 1.0 && pitch == 1.0`, samples bypass directly.
/// - With `keep_pitch == false`, a 4-point cubic Hermite interpolator changes speed and pitch together.
/// - With `keep_pitch == true`, stereo WSOLA (~24 ms Hann window, 50% overlap, ±8 ms correlation search
///   on mono sum `L + R`) preserves phase coherence and pitch while changing tempo.
pub struct Tempo {
    params: Arc<Speed>,
    // WSOLA geometry (in frames)
    win_len: usize,
    hop_len: usize,
    search_radius: usize,
    hann: Vec<f32>,
    // Input ring buffer for WSOLA (stereo frames)
    in_buf: VecDeque<[f32; 2]>,
    in_pos: f64,
    in_eos: bool,
    wsola_started: bool,
    // Natural continuation template from the tail of the previous emitted frame
    overlap_tail: Vec<[f32; 2]>,
    natural_ref: Vec<f32>,
    // Ready output frames emitted by WSOLA (stereo frames)
    wsola_out: VecDeque<[f32; 2]>,
    // Cubic Hermite pitch/varispeed resampler history (4-frame sliding window)
    hist: [[f32; 2]; 4],
    hist_filled: usize,
    resample_phase: f64,
    resample_eos: bool,
}

impl Tempo {
    pub fn new(params: Arc<Speed>, sample_rate: u32) -> Self {
        let sr = sample_rate.max(8_000) as usize;
        // ~12 ms synthesis hop -> ~24 ms Hann window (always even)
        let hop_len = (sr * 12 / 1000).max(64);
        let win_len = hop_len * 2;
        let search_radius = (sr * 8 / 1000).max(32);
        let hann: Vec<f32> = (0..win_len)
            .map(|i| 0.5 * (1.0 - (2.0 * PI * i as f32 / win_len as f32).cos()))
            .collect();
        let max_in_cap = win_len + search_radius * 2 + hop_len * 4;

        Self {
            params,
            win_len,
            hop_len,
            search_radius,
            hann,
            in_buf: VecDeque::with_capacity(max_in_cap),
            in_pos: 0.0,
            in_eos: false,
            wsola_started: false,
            overlap_tail: vec![[0.0; 2]; hop_len],
            natural_ref: vec![0.0; hop_len],
            wsola_out: VecDeque::with_capacity(hop_len * 4),
            hist: [[0.0; 2]; 4],
            hist_filled: 0,
            resample_phase: 0.0,
            resample_eos: false,
        }
    }

    /// Clears internal delay and overlap buffers on seek or track change.
    pub fn reset(&mut self) {
        self.in_buf.clear();
        self.in_pos = 0.0;
        self.in_eos = false;
        self.wsola_started = false;
        self.overlap_tail.fill([0.0; 2]);
        self.natural_ref.fill(0.0);
        self.wsola_out.clear();
        self.hist = [[0.0; 2]; 4];
        self.hist_filled = 0;
        self.resample_phase = 0.0;
        self.resample_eos = false;
    }

    #[inline]
    fn has_buffered_state(&self) -> bool {
        !self.wsola_out.is_empty() || !self.in_buf.is_empty() || self.hist_filled > 0
    }

    /// Produces the next stereo output frame, pulling upstream frames on demand.
    ///
    /// `upstream_eos` must only be `true` once the upstream stream has truly ended; temporary
    /// buffer underruns return `None` without latching permanent EOS.
    pub fn next_frame(
        &mut self,
        upstream_eos: bool,
        mut pull_upstream: impl FnMut() -> Option<[f32; 2]>,
    ) -> Option<[f32; 2]> {
        let speed = self.params.get().clamp(MIN_SPEED, MAX_SPEED);
        let keep_pitch = self.params.keeps_pitch();
        let pitch = self.params.pitch().clamp(0.5, 2.0);

        let speed_neutral = (speed - 1.0).abs() < 1e-4;
        let pitch_neutral = (pitch - 1.0).abs() < 1e-4;

        // Fast bypass when completely neutral and internal buffers are empty.
        if speed_neutral && pitch_neutral && !self.has_buffered_state() {
            return pull_upstream();
        }

        // If returned to neutral after active processing, drain remaining buffered frames cleanly.
        if speed_neutral && pitch_neutral {
            if let Some(f) = self.wsola_out.pop_front() {
                return Some(f);
            }
            if let Some(f) = self.in_buf.pop_front() {
                return Some(f);
            }
            self.reset();
            return pull_upstream();
        }

        if !keep_pitch {
            let ratio = (speed * pitch).clamp(0.25, 4.0) as f64;
            return self.next_resampled(ratio, upstream_eos, &mut pull_upstream);
        }

        let wsola_rate = (speed / pitch).clamp(0.25, 4.0) as f64;
        if (wsola_rate - 1.0).abs() < 1e-4 {
            // Only pitch shift via resampler (when speed == pitch).
            return self.next_resampled(pitch as f64, upstream_eos, &mut pull_upstream);
        }

        if pitch_neutral {
            return self.next_wsola(wsola_rate, upstream_eos, &mut pull_upstream);
        }

        // Both time-stretch and pitch-shift active: WSOLA feeds cubic Hermite resampler.
        let mut pull_stretched =
            |this: &mut Self| this.next_wsola(wsola_rate, upstream_eos, &mut pull_upstream);
        if self.resample_eos && self.hist_filled == 0 {
            return None;
        }
        while self.hist_filled < 4 && !self.resample_eos {
            match pull_stretched(self) {
                Some(frame) => {
                    self.hist[self.hist_filled] = frame;
                    self.hist_filled += 1;
                }
                None => {
                    if upstream_eos {
                        self.resample_eos = true;
                    }
                    break;
                }
            }
        }
        if self.hist_filled == 0 {
            return None;
        }
        if self.hist_filled < 4 {
            if !upstream_eos {
                return None;
            }
            let out = self.hist[0];
            self.hist.copy_within(1..self.hist_filled, 0);
            self.hist_filled -= 1;
            return Some(out);
        }
        let t = self.resample_phase.clamp(0.0, 1.0) as f32;
        let out = [
            hermite(
                self.hist[0][0],
                self.hist[1][0],
                self.hist[2][0],
                self.hist[3][0],
                t,
            ),
            hermite(
                self.hist[0][1],
                self.hist[1][1],
                self.hist[2][1],
                self.hist[3][1],
                t,
            ),
        ];
        self.resample_phase += pitch as f64;
        while self.resample_phase >= 1.0 {
            if let Some(frame) = pull_stretched(self) {
                self.resample_phase -= 1.0;
                self.hist.copy_within(1..4, 0);
                self.hist[3] = frame;
            } else if upstream_eos {
                self.resample_phase -= 1.0;
                self.hist.copy_within(1..4, 0);
                self.hist_filled -= 1;
                self.resample_eos = true;
                if self.hist_filled < 4 {
                    break;
                }
            } else {
                // Keep phase clamped to retry pulling the next frame once buffered.
                self.resample_phase = 1.0;
                break;
            }
        }
        Some(out)
    }

    fn next_resampled(
        &mut self,
        ratio: f64,
        upstream_eos: bool,
        pull: &mut impl FnMut() -> Option<[f32; 2]>,
    ) -> Option<[f32; 2]> {
        while self.hist_filled < 4 && !self.resample_eos {
            let next = self
                .wsola_out
                .pop_front()
                .or_else(|| self.in_buf.pop_front())
                .or_else(&mut *pull);
            match next {
                Some(frame) => {
                    self.hist[self.hist_filled] = frame;
                    self.hist_filled += 1;
                }
                None => {
                    if upstream_eos {
                        self.resample_eos = true;
                    }
                    break;
                }
            }
        }
        if self.hist_filled == 0 {
            return None;
        }
        if self.hist_filled < 4 {
            if !upstream_eos {
                return None;
            }
            let out = self.hist[0];
            self.hist.copy_within(1..self.hist_filled, 0);
            self.hist_filled -= 1;
            return Some(out);
        }
        let t = self.resample_phase.clamp(0.0, 1.0) as f32;
        let out = [
            hermite(
                self.hist[0][0],
                self.hist[1][0],
                self.hist[2][0],
                self.hist[3][0],
                t,
            ),
            hermite(
                self.hist[0][1],
                self.hist[1][1],
                self.hist[2][1],
                self.hist[3][1],
                t,
            ),
        ];
        self.resample_phase += ratio;
        while self.resample_phase >= 1.0 {
            let next = self
                .wsola_out
                .pop_front()
                .or_else(|| self.in_buf.pop_front())
                .or_else(&mut *pull);
            if let Some(frame) = next {
                self.resample_phase -= 1.0;
                self.hist.copy_within(1..4, 0);
                self.hist[3] = frame;
            } else if upstream_eos {
                self.resample_phase -= 1.0;
                self.hist.copy_within(1..4, 0);
                self.hist_filled = self.hist_filled.saturating_sub(1);
                self.resample_eos = true;
                if self.hist_filled < 4 {
                    break;
                }
            } else {
                self.resample_phase = 1.0;
                break;
            }
        }
        Some(out)
    }

    fn next_wsola(
        &mut self,
        rate: f64,
        upstream_eos: bool,
        pull_upstream: &mut impl FnMut() -> Option<[f32; 2]>,
    ) -> Option<[f32; 2]> {
        if let Some(f) = self.wsola_out.pop_front() {
            return Some(f);
        }
        self.produce_wsola_hop(rate, upstream_eos, pull_upstream);
        self.wsola_out.pop_front()
    }

    fn fill_input(
        &mut self,
        needed: usize,
        upstream_eos: bool,
        pull_upstream: &mut impl FnMut() -> Option<[f32; 2]>,
    ) {
        while self.in_buf.len() < needed && !self.in_eos {
            match pull_upstream() {
                Some(f) => self.in_buf.push_back(f),
                None => {
                    if upstream_eos {
                        self.in_eos = true;
                    }
                    break;
                }
            }
        }
    }

    fn produce_wsola_hop(
        &mut self,
        rate: f64,
        upstream_eos: bool,
        pull_upstream: &mut impl FnMut() -> Option<[f32; 2]>,
    ) {
        let min_for_search = self.win_len + self.search_radius * 2 + 2;
        if !self.wsola_started {
            self.fill_input(min_for_search, upstream_eos, pull_upstream);
            if self.in_buf.is_empty() {
                return;
            }
            if !self.in_eos && self.in_buf.len() < min_for_search {
                return;
            }
            if self.in_buf.len() < self.win_len {
                // Short tail at true EOS: pass through directly.
                while let Some(f) = self.in_buf.pop_front() {
                    self.wsola_out.push_back(f);
                }
                return;
            }
            // Initial frame: emit first hop directly and seed tail + natural continuation reference.
            for i in 0..self.hop_len {
                let s = self.in_buf[i];
                self.wsola_out.push_back(s);
            }
            for i in 0..self.hop_len {
                let tail = self.in_buf[self.hop_len + i];
                let w = self.hann[self.hop_len + i];
                self.overlap_tail[i] = [tail[0] * w, tail[1] * w];
                self.natural_ref[i] = tail[0] + tail[1];
            }
            self.in_pos = self.hop_len as f64 * rate;
            self.wsola_started = true;
            return;
        }

        let target = self.in_pos.round().max(0.0) as usize;
        let search_lo = target.saturating_sub(self.search_radius);
        let search_hi = target + self.search_radius;
        let need = search_hi + self.win_len + 1;
        self.fill_input(need, upstream_eos, pull_upstream);

        if !self.in_eos && self.in_buf.len() < need {
            return;
        }

        if self.in_buf.len() < self.win_len {
            // Drain remaining overlap tail at EOF.
            for i in 0..self.hop_len {
                if let Some(s) = self.in_buf.get(i) {
                    let w = self.hann[i];
                    self.wsola_out.push_back([
                        self.overlap_tail[i][0] + s[0] * w,
                        self.overlap_tail[i][1] + s[1] * w,
                    ]);
                } else {
                    self.wsola_out.push_back(self.overlap_tail[i]);
                }
            }
            self.in_buf.clear();
            self.wsola_started = false;
            return;
        }

        let max_start = self.in_buf.len() - self.win_len;
        let lo = search_lo.min(max_start);
        let hi = search_hi.min(max_start);
        let best_start = self.find_best_offset(lo, hi);

        // Overlap-add first half with previous tail, save second half as next tail.
        for i in 0..self.hop_len {
            let s = self.in_buf[best_start + i];
            let w = self.hann[i];
            self.wsola_out.push_back([
                self.overlap_tail[i][0] + s[0] * w,
                self.overlap_tail[i][1] + s[1] * w,
            ]);
        }
        for i in 0..self.hop_len {
            let s = self.in_buf[best_start + self.hop_len + i];
            let w = self.hann[self.hop_len + i];
            self.overlap_tail[i] = [s[0] * w, s[1] * w];
            self.natural_ref[i] = s[0] + s[1];
        }

        self.in_pos += self.hop_len as f64 * rate;

        // Discard input frames safely before the earliest index the next search might touch.
        let keep_floor = self.in_pos.round().max(0.0).min(self.in_buf.len() as f64) as usize;
        let drop_count = keep_floor.saturating_sub(self.search_radius + 4);
        if drop_count > 0 && drop_count < self.in_buf.len() {
            self.in_buf.drain(..drop_count);
            self.in_pos = (self.in_pos - drop_count as f64).max(0.0);
        }
    }

    /// Finds the frame offset in `[lo, hi]` maximizing normalized cross-correlation
    /// against `self.natural_ref` on the mono sum `L + R` (keeping L/R phase locked).
    fn find_best_offset(&self, lo: usize, hi: usize) -> usize {
        if lo >= hi {
            return lo;
        }
        // Stride by 2 samples for speed while keeping phase alignment accurate (< 40 us at 48 kHz).
        let stride = 2usize;
        let mut ref_energy = 0.0f32;
        let mut i = 0usize;
        while i < self.hop_len {
            let r = self.natural_ref[i];
            ref_energy += r * r;
            i += stride;
        }
        if ref_energy < 1e-8 {
            return (lo + hi) / 2;
        }

        let mut best_off = lo;
        let mut best_score = f32::NEG_INFINITY;
        for cand in lo..=hi {
            let mut dot = 0.0f32;
            let mut cand_energy = 0.0f32;
            let mut k = 0usize;
            while k < self.hop_len {
                let s = self.in_buf[cand + k];
                let mono = s[0] + s[1];
                dot += mono * self.natural_ref[k];
                cand_energy += mono * mono;
                k += stride;
            }
            let denom = (ref_energy * cand_energy).sqrt();
            let score = if denom > 1e-8 { dot / denom } else { -1.0 };
            if score > best_score {
                best_score = score;
                best_off = cand;
            }
        }
        best_off
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn estimate_freq_hz(samples: &[[f32; 2]], sample_rate: u32) -> f32 {
        let mut crossings = 0usize;
        for w in samples.windows(2) {
            if w[0][0] <= 0.0 && w[1][0] > 0.0 {
                crossings += 1;
            }
        }
        let secs = samples.len() as f32 / sample_rate as f32;
        crossings as f32 / secs.max(1e-6)
    }

    #[test]
    fn neutral_speed_and_pitch_bypasses_bit_exactly() {
        let params = Arc::new(Speed::default());
        let mut tempo = Tempo::new(params, 48_000);
        let input: Vec<[f32; 2]> = (0..1000)
            .map(|i| [(i as f32 * 0.03).sin(), -(i as f32 * 0.02).cos()])
            .collect();
        let mut idx = 0usize;
        let mut out = Vec::new();
        while let Some(f) = tempo.next_frame(true, || {
            let f = input.get(idx).copied();
            idx += 1;
            f
        }) {
            out.push(f);
        }
        assert_eq!(out.len(), input.len());
        for (a, b) in out.iter().zip(&input) {
            assert_eq!(a[0].to_bits(), b[0].to_bits());
            assert_eq!(a[1].to_bits(), b[1].to_bits());
        }
    }

    #[test]
    fn keep_pitch_scales_duration_and_preserves_frequency() {
        let sr = 48_000u32;
        let in_frames = 48_000usize; // 1.0 s of 440 Hz
        let input: Vec<[f32; 2]> = (0..in_frames)
            .map(|i| {
                let s = (2.0 * PI * 440.0 * i as f32 / sr as f32).sin() * 0.5;
                [s, s]
            })
            .collect();

        for speed in [1.5f32, 0.75f32] {
            let params = Arc::new(Speed::default());
            params.set(speed);
            params.set_keep_pitch(true);
            let mut tempo = Tempo::new(params, sr);
            let mut idx = 0usize;
            let mut out = Vec::new();
            while let Some(f) = tempo.next_frame(true, || {
                let f = input.get(idx).copied();
                idx += 1;
                f
            }) {
                out.push(f);
                if out.len() > in_frames * 2 {
                    break;
                }
            }
            let expected = (in_frames as f32 / speed) as usize;
            let diff = out.len().abs_diff(expected) as f32 / expected as f32;
            assert!(
                diff < 0.08,
                "speed={speed}: got {} frames, expected ~{expected}",
                out.len()
            );
            let mid = &out[out.len() / 4..out.len() * 3 / 4];
            let freq = estimate_freq_hz(mid, sr);
            assert!(
                (freq - 440.0).abs() < 20.0,
                "speed={speed}: expected ~440 Hz, got {freq:.1} Hz"
            );
            assert!(out.iter().all(|f| f[0].is_finite() && f[1].is_finite()));
        }
    }

    #[test]
    fn without_keep_pitch_shifts_frequency_proportionally() {
        let sr = 48_000u32;
        let in_frames = 48_000usize;
        let input: Vec<[f32; 2]> = (0..in_frames)
            .map(|i| {
                let s = (2.0 * PI * 440.0 * i as f32 / sr as f32).sin() * 0.5;
                [s, s]
            })
            .collect();
        let params = Arc::new(Speed::default());
        params.set(1.5);
        params.set_keep_pitch(false);
        let mut tempo = Tempo::new(params, sr);
        let mut idx = 0usize;
        let mut out = Vec::new();
        while let Some(f) = tempo.next_frame(true, || {
            let f = input.get(idx).copied();
            idx += 1;
            f
        }) {
            out.push(f);
        }
        let expected = (in_frames as f32 / 1.5) as usize;
        assert!(out.len().abs_diff(expected) < 64);
        let mid = &out[out.len() / 4..out.len() * 3 / 4];
        let freq = estimate_freq_hz(mid, sr);
        assert!(
            (freq - 660.0).abs() < 20.0,
            "expected ~660 Hz, got {freq:.1} Hz"
        );
    }

    #[test]
    fn recovers_cleanly_after_initial_empty_underrun_when_not_eos() {
        let sr = 48_000u32;
        let input: Vec<[f32; 2]> = (0..24_000)
            .map(|i| {
                let s = (2.0 * PI * 440.0 * i as f32 / sr as f32).sin() * 0.5;
                [s, s]
            })
            .collect();

        for (speed, keep_pitch) in [(1.5f32, true), (1.5f32, false), (0.75f32, true)] {
            let params = Arc::new(Speed::default());
            params.set(speed);
            params.set_keep_pitch(keep_pitch);
            let mut tempo = Tempo::new(params, sr);

            // Simulate 50 empty polls while the network buffer is still filling (`upstream_eos = false`).
            for _ in 0..50 {
                assert!(tempo.next_frame(false, || None).is_none());
            }

            // Now feed real audio samples and ensure `Tempo` did not latch permanent EOS.
            let mut idx = 0usize;
            let mut out = Vec::new();
            for _ in 0..48_000 {
                let eos = idx >= input.len();
                if let Some(f) = tempo.next_frame(eos, || {
                    let f = input.get(idx).copied();
                    idx += 1;
                    f
                }) {
                    out.push(f);
                } else if eos {
                    break;
                }
            }
            assert!(
                out.len() > 8_000,
                "speed={speed} keep_pitch={keep_pitch}: expected recovery after underrun, got {} frames",
                out.len()
            );
            assert!(out.iter().any(|f| f[0].abs() > 0.1));
        }
    }
}
