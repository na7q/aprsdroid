//! Demodulation: recorded audio to soft transmit bits, for the three signal families.
//!
//! * FSK — one tone per symbol on the level's own FFT grid, hopped per symbol, pilots
//!   interleaved into the data region.
//! * single-carrier PSK — a few independent 93.75 Bd carriers, each differentially encoded
//!   along the grid's columns and delayed by a known fraction of a symbol.
//! * OFDM — FFT 256 at 12 kHz with a 32-sample guard, differential along each carrier for the
//!   PSK levels, absolute with a pilot comb for the QAM ones.
//!
//! Each family has a score (detection and timing, computed from tables only), coarse and fine
//! frequency-offset estimators, and a `*_soft` that returns one LLR per transmit bit of the
//! frame in transmit order, for [`crate::frames::decode_frame`]. Soft convention:
//! L = log P(bit = 0) / P(bit = 1).
//!
//! Also here: burst segmentation of a recording by energy ([`bursts`], [`burst_blocks`],
//! [`StreamSegmenter`], [`resegment`]), the analytic signal, frequency shifts.
//!
//! Audio is 12 kHz; `z` is an analytic signal ([`analytic`]), `x` a real one. Positions are
//! `i64` sample indices into the slice handed in.
use crate::numeric::{
    abs2, angle, cdiv, cdiv_direct, cdivr, cmean, cpow_real, convolve_same, convolve_valid, fft_inplace, fft_n, finite, hamming, ifft_inplace, mean,
    median, mixer, median_skip_nan, convolve_same_direct, pairwise, percentile, pow2k, sinc, C64,
};
use crate::tables::{Family, LevelParams, RATE};
use std::collections::HashMap;
use std::f64::consts::PI;
use std::sync::{Mutex, OnceLock};

/// LLRs are clipped to ±this.
pub const LLR_CLIP: f64 = 25.0;
/// Per-carrier receive low-pass half-width of the single-carrier PSK levels where no transmit
/// pulse is known, Hz.
pub const PSK_FILTER_BW: f64 = 60.0;
/// Iterations of the noise-variance fit in [`point_metrics`].
pub const EM_STEPS: usize = 8;
/// Differential OFDM: each cell weighted by its own amplitude.
pub const OFDM_CELL_WEIGHT: bool = true;
/// Single-carrier PSK: each symbol weighted by its own amplitude.
pub const PSK_AMP_WEIGHT: bool = true;
/// Coarse frequency search range, Hz either way.
pub const AFC_RANGE: f64 = 110.0;
/// Below this a coarse estimate is taken as no offset, Hz.
pub const AFC_DEADBAND: f64 = 2.0;

const Z0: C64 = C64 { re: 0.0, im: 0.0 };

// --- audio ----------------------------------------------------------------------------------

/// Analytic signal of a real recording (one FFT bin then picks out one carrier, no image).
pub fn analytic(v: &[f64]) -> Vec<C64> {
    let n = v.len();
    if n == 0 {
        return Vec::new();
    }
    let mut spec: Vec<C64> = v.iter().map(|&x| C64::new(x, 0.0)).collect();
    fft_inplace(&mut spec);
    let mut h = vec![0.0; n];
    h[0] = 1.0;
    for e in h.iter_mut().take(n.div_ceil(2)).skip(1) {
        *e = 2.0;
    }
    if n % 2 == 0 {
        h[n / 2] = 1.0;
    }
    for (s, &w) in spec.iter_mut().zip(h.iter()) {
        *s *= w;
    }
    ifft_inplace(&mut spec);
    spec
}

/// The real part of an analytic signal.
pub fn real(z: &[C64]) -> Vec<f64> {
    z.iter().map(|c| c.re).collect()
}

/// Mix an analytic signal down by `df` Hz, time counted from sample `origin`.
pub fn shift(z: &[C64], df: f64, origin: i64) -> Vec<C64> {
    if df == 0.0 {
        return z.to_vec();
    }
    z.iter()
        .enumerate()
        .map(|(i, &v)| v * mixer(df, (i as i64 + origin) as f64, RATE))
        .collect()
}

/// Shift a real recording up by `df` Hz (for testing a receiver's AFC).
pub fn shift_real(x: &[f64], df: f64) -> Vec<f64> {
    if df == 0.0 {
        return x.to_vec();
    }
    real(&shift(&analytic(x), -df, 0))
}

// --- segmentation ----------------------------------------------------------------------------

/// `noise_floor`'s minimum-statistics window, in blocks (~2 s).
pub const GAP_WINDOW: usize = 94;
/// Share of windows whose quietest block is digital silence above which gaps are silent.
pub const GAP_SHARE: f64 = 0.25;
/// Windows needed to judge the gaps.
pub const GAP_MIN_WINDOWS: usize = 10;
/// Edge hysteresis over the noise floor (+3 dB).
pub const EDGE_FLOOR: f64 = 1.4;
/// Finding a burst under a noise floor (+4 dB on the smoothed envelope).
pub const CORE_FLOOR: f64 = 1.6;
/// Smoothing of the envelope, blocks.
pub const SMOOTH_BLOCKS: usize = 8;
/// Most an edge may grow, blocks.
pub const EDGE_MAX_BLOCKS: usize = 230;
/// A floor below this is digital silence.
pub const QUIET_FLOOR: f64 = 1e-4;

/// RMS of each whole `block` of `x`.
pub fn block_energy(x: &[f64], block: usize) -> Vec<f64> {
    x.chunks_exact(block)
        .map(|c| {
            let sq: Vec<f64> = c.iter().map(|v| v.abs() * v.abs()).collect();
            (pairwise(&sq) / block as f64).sqrt()
        })
        .collect()
}

/// Transmissions in a recording, as (start, end) samples, from signal energy.
pub fn bursts(x: &[f64], thresh: f64, block: usize, min_samples: usize, close_blocks: usize) -> Vec<(usize, usize)> {
    let energy = block_energy(x, block);
    burst_blocks(&energy, thresh, min_samples.div_ceil(block), close_blocks, None, None)
        .into_iter()
        .map(|(s, e)| (s * block, e * block))
        .collect()
}

/// [`bursts`] with the default parameters (threshold 0.02, blocks of 256, at least 4096
/// samples, gaps of one block closed).
pub fn bursts_default(x: &[f64]) -> Vec<(usize, usize)> {
    bursts(x, 0.02, 256, 4096, 1)
}

/// The share of `window`-block stretches (between the first and last sound) whose quietest
/// block is under [`QUIET_FLOOR`]; 0 with fewer than [`GAP_MIN_WINDOWS`] stretches.
pub fn silent_windows(energy: &[f64], window: usize) -> f64 {
    let first = energy.iter().position(|&e| e >= QUIET_FLOOR);
    let last = energy.iter().rposition(|&e| e >= QUIET_FLOOR);
    let (Some(a), Some(b)) = (first, last) else { return 0.0 };
    let e = &energy[a..=b];
    let n = e.len() / window;
    if n < GAP_MIN_WINDOWS {
        return 0.0;
    }
    let quiet: Vec<f64> = e[..n * window]
        .chunks_exact(window)
        .map(|w| if w.iter().cloned().fold(f64::INFINITY, f64::min) < QUIET_FLOOR { 1.0 } else { 0.0 })
        .collect();
    mean(&quiet)
}

/// The noise floor: the 5th-percentile block level of `stats` (`energy` by default), or 0
/// where the gaps of every envelope in `gaps` (`[energy]` by default) are digital silence.
pub fn noise_floor(energy: &[f64], stats: Option<&[f64]>, gaps: Option<&[&[f64]]>) -> f64 {
    let stats = match stats {
        Some(s) if !s.is_empty() => s,
        _ => energy,
    };
    if stats.is_empty() {
        return 0.0;
    }
    let floor = percentile(stats, 5.0);
    let silent = match gaps {
        None => silent_windows(energy, GAP_WINDOW) >= GAP_SHARE,
        Some(g) => g.iter().all(|e| silent_windows(e, GAP_WINDOW) >= GAP_SHARE),
    };
    if floor >= QUIET_FLOOR && silent {
        return 0.0;
    }
    floor
}

/// [`bursts`] on a block envelope, as (start, end) block indices; `stats` are the blocks the
/// floor and peak are measured on and `gaps` those the gaps are judged on.
pub fn burst_blocks(
    energy: &[f64],
    thresh: f64,
    min_blocks: usize,
    close_blocks: usize,
    stats: Option<&[f64]>,
    gaps: Option<&[&[f64]]>,
) -> Vec<(usize, usize)> {
    if energy.is_empty() {
        return Vec::new();
    }
    let st = match stats {
        Some(s) if !s.is_empty() => s,
        _ => energy,
    };
    let peak = st.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    let floor = noise_floor(energy, Some(st), gaps);
    let mut level = (thresh * peak).max(3.0 * floor).min(0.3 * peak);
    if level <= floor {
        level = (floor.max(1e-12) * percentile(st, 90.0)).sqrt();
    }
    let mut on: Vec<bool> = energy.iter().map(|&e| e > level).collect();
    if floor >= QUIET_FLOOR {
        let smooth = convolve_same_direct(energy, &[1.0 / SMOOTH_BLOCKS as f64; SMOOTH_BLOCKS]);
        for (o, s) in on.iter_mut().zip(smooth.iter()) {
            *o |= *s > CORE_FLOOR * floor;
        }
    }
    let spans = runs(&mut on, close_blocks)
        .into_iter()
        .filter(|(s, e)| e - s >= min_blocks)
        .collect();
    extend_faded(energy, spans, floor)
}

/// Close gaps of up to `close` false entries between true ones, then the (start, end) runs.
fn runs(on: &mut [bool], close: usize) -> Vec<(usize, usize)> {
    let live: Vec<usize> = (0..on.len()).filter(|&i| on[i]).collect();
    for w in live.windows(2) {
        let (a, b) = (w[0], w[1]);
        if 1 < b - a && b - a <= close + 1 {
            for v in on[a..b].iter_mut() {
                *v = true;
            }
        }
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i < on.len() {
        if on[i] {
            let s = i;
            while i < on.len() && on[i] {
                i += 1;
            }
            out.push((s, i));
        } else {
            i += 1;
        }
    }
    out
}

fn extend_faded(energy: &[f64], spans: Vec<(usize, usize)>, floor: f64) -> Vec<(usize, usize)> {
    if floor < QUIET_FLOOR || spans.is_empty() {
        return spans;
    }
    let smooth = convolve_same_direct(energy, &[1.0 / SMOOTH_BLOCKS as f64; SMOOTH_BLOCKS]);
    let above: Vec<bool> = smooth.iter().map(|&s| s > EDGE_FLOOR * floor).collect();
    let mut out = Vec::with_capacity(spans.len());
    for (i, &(s, e)) in spans.iter().enumerate() {
        let (mut s, mut e) = (s as i64, e as i64);
        let lo0 = if i > 0 { spans[i - 1].1 as i64 } else { 0 };
        let hi0 = if i + 1 < spans.len() { spans[i + 1].0 as i64 } else { energy.len() as i64 };
        let lo = (if i > 0 { lo0 + (s - lo0).div_euclid(2) } else { lo0 }).max(s - EDGE_MAX_BLOCKS as i64);
        let hi = (if i + 1 < spans.len() { hi0 - (hi0 - e).div_euclid(2) } else { hi0 }).min(e + EDGE_MAX_BLOCKS as i64);
        while s > lo && above[(s - 1) as usize] {
            s -= 1;
        }
        while e < hi && above[e as usize] {
            e += 1;
        }
        out.push((s as usize, e as usize));
    }
    out
}

/// Re-cut one burst `x[b0..b1]` by a threshold relative to that burst: the geometric mean of
/// the `lo` and `hi` percentiles of its envelope smoothed over `smooth` blocks, gaps of up to
/// `close_blocks` closed, pieces of at least `min_samples`, each widened by `pad`.
#[allow(clippy::too_many_arguments)]
pub fn resegment(
    x: &[f64],
    b0: usize,
    b1: usize,
    block: usize,
    smooth: usize,
    lo: f64,
    hi: f64,
    close_blocks: usize,
    min_samples: usize,
    pad: usize,
) -> Vec<(usize, usize)> {
    let mut energy = block_energy(&x[b0..b1], block);
    if smooth > 1 {
        energy = convolve_same_direct(&energy, &vec![1.0 / smooth as f64; smooth]);
    }
    if energy.is_empty() {
        return Vec::new();
    }
    let level = (percentile(&energy, lo).max(1e-12) * percentile(&energy, hi)).sqrt();
    let mut on: Vec<bool> = energy.iter().map(|&e| e > level).collect();
    if !on.iter().any(|&v| v) {
        return Vec::new();
    }
    runs(&mut on, close_blocks)
        .into_iter()
        .filter(|(s, e)| (e - s) * block >= min_samples)
        .map(|(s, e)| ((b0 + s * block).saturating_sub(pad).max(b0), (b0 + e * block + pad).min(b1)))
        .collect()
}

/// [`bursts`] for audio that arrives a piece at a time: the same rule over the envelope heard
/// so far (or its last [`StreamSegmenter::WINDOW_BLOCKS`]), each burst released once nothing
/// later can move it.
#[derive(Clone, Debug)]
pub struct StreamSegmenter {
    pub block: usize,
    pub thresh: f64,
    pub close_blocks: usize,
    pub min_blocks: usize,
    pub energy: Vec<f64>,
    tail: Vec<f64>,
    /// Released bursts, in blocks.
    pub released: Vec<(usize, usize)>,
    /// Spans clipped to start after a released one.
    pub overlaps: usize,
    pub first_sound: Option<usize>,
    open: usize,
}

impl StreamSegmenter {
    /// The envelope history the noise statistics take, blocks: 150 s of 256-sample blocks
    /// at 48 kHz.
    pub const WINDOW_BLOCKS: usize = 28125;
    pub const QUIET_HOLD: usize = 8;
    /// Block energy below this is silence.
    pub const SILENT: f64 = 1e-6;
    /// The share of silent blocks in the last [`Self::NOISY_AFTER`] below which silent blocks
    /// are left out of the statistics.
    pub const SILENT_SHARE: f64 = 0.05;
    /// Blocks after the first sound before the statistics start there (about 2.5 s of
    /// 256-sample blocks at 48 kHz); earlier, they take the whole envelope.
    pub const SETTLE: usize = 470;
    /// The recent span the silent share is measured over, blocks: 15 s of 256-sample blocks
    /// at 48 kHz, rounded down.
    pub const NOISY_AFTER: usize = 2812;

    pub fn new(block: usize, thresh: f64, min_samples: usize, close_blocks: usize) -> Self {
        StreamSegmenter {
            block,
            thresh,
            close_blocks,
            min_blocks: min_samples.div_ceil(block),
            energy: Vec::new(),
            tail: Vec::new(),
            released: Vec::new(),
            overlaps: 0,
            first_sound: None,
            open: 0,
        }
    }

    /// Samples taken into the envelope.
    pub fn samples(&self) -> usize {
        self.energy.len() * self.block
    }

    /// Take more audio; the bursts it released, as (start, end) samples.
    pub fn feed(&mut self, x: &[f64]) -> Vec<(usize, usize)> {
        let mut buf = std::mem::take(&mut self.tail);
        buf.extend_from_slice(x);
        let whole = buf.len() / self.block * self.block;
        if whole > 0 {
            let e = block_energy(&buf[..whole], self.block);
            self.energy.extend(e);
        }
        self.tail = buf[whole..].to_vec();
        self.release(false)
    }

    /// The end of the audio: release everything still open.
    pub fn close(&mut self) -> Vec<(usize, usize)> {
        self.release(true)
    }

    /// The earliest sample an unreleased burst can start at.
    pub fn open_from(&self) -> usize {
        self.open * self.block
    }

    /// The earliest sample a burst released later can start at: the end of the last one
    /// released, or the start of the envelope window when that is later. A stretch that has
    /// no burst yet can still give one there once the window's threshold falls.
    pub fn release_from(&self) -> usize {
        let t = self.energy.len();
        let last = self.released.last().map_or(0, |r| r.1);
        last.max(t.saturating_sub(Self::WINDOW_BLOCKS)).min(t) * self.block
    }

    /// The first block an unreleased burst can start at.
    pub fn open_block(&self) -> usize {
        self.open
    }

    /// Forget the envelope's first `drop` blocks: every position moves back by `drop`, and of
    /// the released bursts the last four that end after it are kept.
    pub fn drop_front(&mut self, drop: usize) {
        self.energy.drain(..drop.min(self.energy.len()));
        let keep = self.released.len().saturating_sub(4);
        self.released = self.released[keep..].iter().filter(|r| r.1 > drop).map(|&(s, e)| (s.saturating_sub(drop), e - drop)).collect();
        if let Some(f) = self.first_sound {
            self.first_sound = Some(f.saturating_sub(drop));
        }
        self.open = self.open.saturating_sub(drop);
    }

    /// Whether the stream has a noise floor.
    pub fn noisy(&mut self) -> bool {
        let st = self.stats();
        let (g0, g1) = self.gaps();
        !st.is_empty() && noise_floor(&st, Some(&st), Some(&[g0, g1])) >= QUIET_FLOOR
    }

    fn stats(&mut self) -> Vec<f64> {
        let t = self.energy.len();
        if self.first_sound.is_none() {
            match self.energy.iter().position(|&e| e >= Self::SILENT) {
                None => return Vec::new(),
                Some(i) => self.first_sound = Some(i),
            }
        }
        let fs = self.first_sound.unwrap();
        let start = if t - fs >= Self::SETTLE { fs } else { 0 };
        let w0 = start.max(t.saturating_sub(Self::WINDOW_BLOCKS));
        let st = &self.energy[w0..];
        if st.len() >= Self::NOISY_AFTER {
            let recent = &st[st.len() - Self::NOISY_AFTER..];
            let share = mean(&recent.iter().map(|&e| if e < Self::SILENT { 1.0 } else { 0.0 }).collect::<Vec<_>>());
            if share < Self::SILENT_SHARE {
                return st.iter().copied().filter(|&e| e >= Self::SILENT).collect();
            }
        }
        st.to_vec()
    }

    fn gaps(&self) -> (&[f64], &[f64]) {
        let t = self.energy.len();
        let w0 = t.saturating_sub(Self::WINDOW_BLOCKS);
        (&self.energy[w0..], &self.energy[w0.max(t.saturating_sub(Self::NOISY_AFTER))..])
    }

    fn release(&mut self, last_call: bool) -> Vec<(usize, usize)> {
        let t = self.energy.len();
        self.open = self.released.last().map(|r| r.1).unwrap_or(0);
        if t < 2 * SMOOTH_BLOCKS {
            return Vec::new();
        }
        let w0 = t.saturating_sub(Self::WINDOW_BLOCKS);
        let st = self.stats();
        if st.is_empty() {
            self.open = t;
            return Vec::new();
        }
        let (g0, g1) = self.gaps();
        let gaps = [g0, g1];
        let spans: Vec<(usize, usize)> =
            burst_blocks(&self.energy[w0..], self.thresh, self.min_blocks, self.close_blocks, Some(&st), Some(&gaps))
                .into_iter()
                .map(|(s, e)| (s + w0, e + w0))
                .collect();
        let noisy = noise_floor(&st, Some(&st), Some(&gaps)) >= QUIET_FLOOR;
        let mut last = self.released.last().map(|r| r.1).unwrap_or(0);
        let mut out = Vec::new();
        for (i, &(s0, e)) in spans.iter().enumerate() {
            let mut s = s0;
            if e <= last {
                continue;
            }
            if !last_call {
                if e >= t {
                    break;
                }
                let later = i + 1 < spans.len();
                let ok = if noisy {
                    (later && t - e >= SMOOTH_BLOCKS) || t - e >= EDGE_MAX_BLOCKS
                } else {
                    t - e >= Self::QUIET_HOLD
                };
                if !ok {
                    break;
                }
            }
            if s < last {
                self.overlaps += 1;
                s = last;
                if e - s < self.min_blocks {
                    continue;
                }
            }
            self.released.push((s, e));
            last = e;
            out.push((s * self.block, e * self.block));
        }
        self.open = spans.iter().find(|&&(_, e)| e > last).map(|&(s, _)| s.max(last)).unwrap_or(t);
        out
    }
}

/// [`bursts`] as [`StreamSegmenter`] finds them with `x` fed `chunk` samples at a time, and
/// whether it took the stream to have a noise floor.
pub fn stream_bursts(x: &[f64], chunk: usize) -> (Vec<(usize, usize)>, bool) {
    let mut seg = StreamSegmenter::new(256, 0.02, 4096, 1);
    let mut out = Vec::new();
    for c in x.chunks(chunk) {
        out.extend(seg.feed(c));
    }
    out.extend(seg.close());
    let noisy = seg.noisy();
    (out, noisy)
}

// --- frequency offset ---------------------------------------------------------------------

fn lowpass(bw: f64, taps: usize) -> Vec<f64> {
    let w = hamming(taps);
    let h: Vec<f64> = (0..taps)
        .map(|i| {
            let m = (i as f64 - (taps - 1) as f64 / 2.0) / RATE;
            2.0 * bw / RATE * sinc(2.0 * bw * m) * w[i]
        })
        .collect();
    let s = pairwise(&h);
    h.iter().map(|v| v / s).collect()
}

/// Coarse frequency offset of a single-carrier PSK burst `z[b0..b1]`, Hz: the phase of each
/// carrier's lag-`lag` baseband autocorrelation, re-read with the filters moved onto each
/// estimate (at most `rounds` times, until it moves by less than 0.2 Hz).
pub fn psk_coarse(z: &[C64], b0: usize, b1: usize, p: &LevelParams) -> f64 {
    psk_coarse_with(z, b0, b1, p, 32, 5)
}

/// [`psk_coarse`] with an explicit lag and round count.
pub fn psk_coarse_with(z: &[C64], b0: usize, b1: usize, p: &LevelParams, lag: usize, rounds: usize) -> f64 {
    let seg = &z[b0..b1];
    if seg.len() < 8 * lag + 256 {
        return 0.0;
    }
    let fr = &p.freqs[..p.carriers.min(p.freqs.len())];
    let sp = if fr.len() > 1 {
        fr.windows(2).map(|w| w[1] - w[0]).fold(f64::INFINITY, f64::min)
    } else {
        2.0 * AFC_RANGE
    };
    let h = lowpass(AFC_RANGE.min(sp / 2.0), 129);
    let t: Vec<f64> = (b0..b1).map(|n| n as f64 / RATE).collect();
    let mut df = 0.0;
    for _ in 0..rounds {
        let mut acc = Z0;
        for &f in fr {
            let w = -2.0 * PI * (f + df);
            let mixed: Vec<C64> = seg
                .iter()
                .zip(t.iter())
                .map(|(&v, &tt)| {
                    let a = w * tt;
                    v * C64::new(a.cos(), a.sin())
                })
                .collect();
            let zb = convolve_valid(&mixed, &h);
            if zb.len() > lag {
                let prods: Vec<C64> = (0..zb.len() - lag).map(|i| zb[i].conj() * zb[i + lag]).collect();
                acc += pairwise(&prods);
            }
        }
        if acc == Z0 {
            return 0.0;
        }
        let step = angle(acc) * RATE / (2.0 * PI * lag as f64);
        df = (df + step).clamp(-AFC_RANGE, AFC_RANGE);
        if step.abs() < 0.2 {
            break;
        }
    }
    df
}

/// Coarse frequency offset of an OFDM burst `z[b0..b1]`, Hz: the fraction of a bin from the
/// cyclic guard, whole bins from the energy of the level's rows.
pub fn ofdm_coarse(z: &[C64], b0: usize, b1: usize, p: &LevelParams) -> f64 {
    let (n, per) = (p.sps(), p.period());
    let g = per as i64 - n as i64;
    let seg = &z[b0..b1];
    if seg.len() < n {
        return 0.0;
    }
    let nper = (seg.len() - n) / per;
    if g <= 0 || nper < 8 {
        return 0.0;
    }
    let g = g as usize;
    let mut s = vec![Z0; per];
    for r in 0..nper {
        for (j, sv) in s.iter_mut().enumerate() {
            let i = r * per + j;
            *sv += seg[i] * seg[n + i].conj();
        }
    }
    let ext: Vec<C64> = s.iter().chain(s[..g - 1].iter()).copied().collect();
    let run: Vec<C64> = (0..per)
        .map(|r| {
            let mut a = Z0;
            for j in 0..g {
                a += ext[r + j];
            }
            a
        })
        .collect();
    let mut r = 0;
    for i in 1..per {
        if run[i].norm() > run[r].norm() {
            r = i;
        }
    }
    let frac = -angle(run[r]) * RATE / (2.0 * PI * n as f64);
    let w0 = r + g / 2;
    if seg.len() < w0 + n {
        return frac;
    }
    let k = (seg.len() - w0 - n) / per;
    if k < 4 {
        return frac;
    }
    let mut power = vec![0.0; n];
    let mut buf = vec![Z0; n];
    for kk in 0..k {
        for (j, b) in buf.iter_mut().enumerate() {
            let i = w0 + per * kk + j;
            *b = seg[i] * mixer(frac, (b0 + i) as f64, RATE);
        }
        fft_inplace(&mut buf);
        for (pw, c) in power.iter_mut().zip(buf.iter()) {
            *pw += abs2(*c);
        }
    }
    let span = (AFC_RANGE / (RATE / n as f64)).ceil() as i64;
    let mut best: Option<(f64, i64, i64)> = None;
    for j in -span..=span {
        let vals: Vec<f64> = p.rows.iter().map(|&r| power[(r as i64 + j).rem_euclid(n as i64) as usize]).collect();
        let e = pairwise(&vals);
        let key = (e, -j.abs());
        if best.is_none_or(|(be, bj, _)| key.0 > be || (key.0 == be && key.1 > bj)) {
            best = Some((key.0, key.1, j));
        }
    }
    frac + best.unwrap().2 as f64 * RATE / n as f64
}

/// How much of `z[b0..b1]` repeats as an OFDM cyclic guard: per phase of the `n + guard`
/// period, the `guard` samples from that phase in every period correlated with the samples `n`
/// later, |sum of z[i]·conj(z[i + n])| over the mean power of both, the largest over the phases
/// (0..1; an OFDM burst well over the noise near 1, PSK, FSK and noise near 0).
pub fn guard_corr(z: &[C64], b0: usize, b1: usize, n: usize, guard: usize) -> f64 {
    let per = n + guard;
    let b1 = b1.min(z.len());
    if b1 <= b0 + n + per {
        return 0.0;
    }
    let seg = &z[b0..b1];
    let nper = (seg.len() - n) / per;
    let mut s = vec![Z0; per];
    let mut e = vec![0.0; per];
    for r in 0..nper {
        for j in 0..per {
            let (a, b) = (seg[r * per + j], seg[r * per + j + n]);
            s[j] += a * b.conj();
            e[j] += 0.5 * (abs2(a) + abs2(b));
        }
    }
    let mut best = 0.0;
    for r in 0..per {
        let (mut a, mut p) = (Z0, 0.0);
        for j in 0..guard {
            a += s[(r + j) % per];
            p += e[(r + j) % per];
        }
        if p > 0.0 {
            best = f64::max(best, a.norm() / p);
        }
    }
    best
}

/// Coarse frequency offset of an FSK frame timed at `start`, Hz: the sub-bin shift of the
/// tone grid in steps of 1/`over` bin, whole bins from the pilot symbols' tones.
pub fn fsk_coarse(z: &[C64], start: i64, p: &LevelParams) -> f64 {
    fsk_coarse_with(z, start, p, 4)
}

/// [`fsk_coarse`] with an explicit oversampling.
pub fn fsk_coarse_with(z: &[C64], start: i64, p: &LevelParams, over: usize) -> f64 {
    let (nsym, n) = (p.fsk_symbols(), p.sps());
    if start < 0 || start as usize + nsym * n > z.len() {
        return 0.0;
    }
    let start = start as usize;
    let binhz = RATE / n as f64;
    let on = over * n;
    let span = (AFC_RANGE / binhz * over as f64).ceil() as i64;
    let tones: Vec<i64> = (p.base..p.base + p.span).map(|b| (over * b) as i64).collect();
    let ms: Vec<i64> = (-span - 1..span + 2).collect();
    let power: Vec<Vec<f64>> = (0..nsym)
        .map(|r| fft_n(&z[start + r * n..start + (r + 1) * n], on).iter().map(|c| abs2(*c)).collect())
        .collect();
    let energy: Vec<f64> = ms
        .iter()
        .map(|&m| {
            let mx: Vec<f64> = power
                .iter()
                .map(|row| {
                    tones
                        .iter()
                        .map(|&t| row[(t + m).rem_euclid(on as i64) as usize])
                        .fold(f64::NEG_INFINITY, f64::max)
                })
                .collect();
            pairwise(&mx)
        })
        .collect();
    let inner = &energy[1..energy.len() - 1];
    let mut i = 0;
    for j in 1..inner.len() {
        if inner[j] > inner[i] {
            i = j;
        }
    }
    let i = i + 1;
    let (y0, y1, y2) = (energy[i - 1], energy[i], energy[i + 1]);
    let d = y0 - 2.0 * y1 + y2;
    let frac = if d != 0.0 { (-0.5 * (y2 - y0) / d).clamp(-0.5, 0.5) } else { 0.0 };
    let npil = p.data_syms + p.fsk_pilots();
    let pil: Vec<usize> = (0..npil).filter(|&j| p.pilot_flags[j] == 1).collect();
    let mut best = ms[i];
    if !pil.is_empty() {
        let (base, sp) = (p.base as i64, p.span as i64);
        let ptone: Vec<i64> = pil
            .iter()
            .map(|&j| over as i64 * ((p.hop[j] + p.spacing as i64 * p.pilot_values[j] - base).rem_euclid(sp) + base))
            .collect();
        let cands: Vec<i64> =
            ms[1..ms.len() - 1].iter().copied().filter(|&m| (m - ms[i]).rem_euclid(over as i64) == 0).collect();
        let mut top = -1.0;
        for k in -2i64..=2 {
            let pos: Vec<i64> = pil.iter().map(|&j| start as i64 + n as i64 * (k + p.pre as i64 + j as i64)).collect();
            let (mn, mx) = (*pos.iter().min().unwrap(), *pos.iter().max().unwrap());
            if mn < 0 || mx + n as i64 > z.len() as i64 {
                continue;
            }
            let s: Vec<Vec<f64>> = pos
                .iter()
                .map(|&q| {
                    let row: Vec<f64> =
                        fft_n(&z[q as usize..q as usize + n], on).iter().map(|c| abs2(*c)).collect();
                    let tot = pairwise(&row) + 1e-30;
                    row.iter().map(|v| v / tot).collect()
                })
                .collect();
            for &m in &cands {
                let vals: Vec<f64> =
                    (0..pil.len()).map(|r| s[r][(ptone[r] + m).rem_euclid(on as i64) as usize]).collect();
                let e = pairwise(&vals);
                if e > top + 1e-12 || ((e - top).abs() <= 1e-12 && (m - ms[i]).abs() < (best - ms[i]).abs()) {
                    best = m;
                    top = e;
                }
            }
        }
    }
    (best as f64 + frac) * binhz / over as f64
}

/// Fine frequency offset of an FSK burst, Hz: the median sub-bin position of its tones.
pub fn fsk_offset(x: &[f64], start: i64, p: &LevelParams) -> f64 {
    if start < 0 || start as usize + p.fsk_symbols() * p.sps() > x.len() {
        return 0.0;
    }
    let power = fsk_powers(x, start as usize, p);
    let n = p.sps();
    let (lo, hi) = (p.base - 1, p.base + p.span + 1);
    let w = hi - lo;
    let mut fr = Vec::new();
    let mut kept = 0;
    for r in 0..p.fsk_symbols() {
        let band = &power[r * n + lo..r * n + hi];
        let mut pk = 0;
        for j in 1..w {
            if band[j] > band[pk] {
                pk = j;
            }
        }
        if pk > 0 && pk < w - 1 {
            kept += 1;
            let (y0, y1, y2) = (band[pk - 1], band[pk], band[pk + 1]);
            let d = y0 - 2.0 * y1 + y2;
            let f = if d != 0.0 { -0.5 * (y2 - y0) / d } else { 0.0 };
            if f.abs() < 0.5 {
                fr.push(f);
            }
        }
    }
    if kept < 8 {
        return 0.0;
    }
    median(&fr) * RATE / p.sps() as f64
}

/// Fine frequency offset of a single-carrier PSK burst, Hz: the common rotation of
/// consecutive differential symbols, folded by the constellation order.
pub fn psk_offset(bands: &[Vec<C64>], off: i64, p: &LevelParams, scr: &[[C64; 13]]) -> f64 {
    let sps = p.sps() as i64;
    let order = 1usize << p.bits;
    let delays = p.delays();
    let mut acc = Z0;
    for (c, z) in bands.iter().enumerate() {
        let cols: Vec<usize> = (2..p.width.min(80)).collect();
        if cols.is_empty() {
            continue;
        }
        let idx: Vec<i64> = cols.iter().map(|&k| k as i64 * sps + off + delays[c] as i64).collect();
        if idx.iter().max().unwrap() + 1 >= z.len() as i64 || idx.iter().min().unwrap() - sps < 0 {
            continue;
        }
        let mut us = Vec::new();
        for (&k, &i) in cols.iter().zip(idx.iter()) {
            let ratio = cdiv(scr[k][c].conj(), scr[k - 1][c].conj());
            let e = cdiv(cdiv(z[i as usize], z[(i - sps) as usize]), ratio);
            if finite(e) && e.norm() > 1e-12 {
                us.push(pow2k(cdivr(e, e.norm()), p.bits));
            }
        }
        if !us.is_empty() {
            acc += pairwise(&us);
        }
    }
    if acc == Z0 {
        return 0.0;
    }
    angle(acc) / order as f64 / (2.0 * PI) * RATE / p.sps() as f64
}

/// Fine frequency offset of an OFDM burst, Hz: the differential rotation for the PSK levels,
/// the pilot comb's rotation over eight periods for the QAM ones.
pub fn ofdm_offset(z: &[C64], start: i64, p: &LevelParams, scr: &[&[C64]], comb: Option<&[&[C64]]>) -> f64 {
    let Some(cells) = ofdm_cells(z, start, p, None) else { return 0.0 };
    let ncol = cells.len();
    if p.bits >= 4 {
        if let Some(comb) = comb {
            let mut acc = Z0;
            for k in 0..p.carriers {
                let cols: Vec<usize> =
                    p.comb_columns(k).into_iter().filter(|&c| c < ncol && comb[k][c].norm() > 1e-9).collect();
                if cols.len() < 2 {
                    continue;
                }
                let q: Vec<C64> = cols
                    .iter()
                    .map(|&c| cdiv(cells[c][k], comb[k][c]))
                    .filter(|&q| finite(q) && q.norm() > 1e-12)
                    .collect();
                if q.len() < 2 {
                    continue;
                }
                let q: Vec<C64> = q.iter().map(|&v| cdivr(v, v.norm())).collect();
                let prods: Vec<C64> = (1..q.len()).map(|i| q[i] * q[i - 1].conj()).collect();
                acc += pairwise(&prods);
            }
            if acc == Z0 {
                return 0.0;
            }
            let gap = 8.0 * p.period() as f64;
            return angle(acc) / (2.0 * PI) * RATE / gap;
        }
    }
    let (est, ok) = ofdm_est(&cells, p, scr, comb);
    let order = p.points.len();
    let mut es = Vec::new();
    for k in 0..p.carriers {
        let mut use_ = vec![false; ncol];
        for &c in p.data_columns(k) {
            if c < ncol {
                use_[c] = true;
            }
        }
        for c in 0..ncol {
            // carrier-major, column order: the cells of [carrier][column] in row-major order
            let e = est[k][c];
            if use_[c] && ok[k][c] && finite(e) && e.norm() > 1e-12 {
                es.push(e);
            }
        }
    }
    if es.is_empty() {
        return 0.0;
    }
    let us: Vec<C64> = es.iter().map(|&e| cpow_int(cdivr(e, e.norm()), order)).collect();
    let acc = pairwise(&us);
    angle(acc) / order as f64 / (2.0 * PI) * RATE / p.period() as f64
}

/// A complex number to a non-negative integer power: direct products up to 3, binary
/// exponentiation (low bit first) above.
fn cpow_int(a: C64, n: usize) -> C64 {
    match n {
        0 => C64::new(1.0, 0.0),
        1 => a,
        2 => a * a,
        3 => a * a * a,
        _ => {
            let mut aa = C64::new(1.0, 0.0);
            let mut p = a;
            let mut mask = 1usize;
            loop {
                if n & mask != 0 {
                    aa *= p;
                }
                mask <<= 1;
                if n < mask {
                    break;
                }
                p *= p;
            }
            aa
        }
    }
}

// --- soft values ---------------------------------------------------------------------------

/// Per-symbol log-likelihoods (`rows` x `m`, row-major) over 2^bits candidates to one LLR per
/// bit, MSB first, clipped to ±[`LLR_CLIP`].
pub fn bit_llrs(metrics: &[f64], m: usize, bits: usize) -> Vec<f64> {
    let rows = if m == 0 { 0 } else { metrics.len() / m };
    let mut out = vec![0.0; rows * bits];
    for r in 0..rows {
        let row = &metrics[r * m..(r + 1) * m];
        for j in 0..bits {
            let sh = bits - 1 - j;
            let (mut top0, mut top1) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
            for (u, &v) in row.iter().enumerate() {
                if (u >> sh) & 1 == 1 {
                    if v > top1 {
                        top1 = v;
                    }
                } else if v > top0 {
                    top0 = v;
                }
            }
            let (mut s0, mut s1) = (0.0, 0.0);
            for (u, &v) in row.iter().enumerate() {
                if (u >> sh) & 1 == 1 {
                    s1 += (v - top1).exp();
                } else {
                    s0 += (v - top0).exp();
                }
            }
            let llr = (top0 + s0.ln()) - (top1 + s1.ln());
            out[r * bits + j] = llr.max(-LLR_CLIP).min(LLR_CLIP);
        }
    }
    out
}

/// Log-likelihoods of each constellation point for recovered symbols `est` (`n` x `points`,
/// row-major): `-d²/var`, the common variance fitted by EM over the constellation on the
/// distances divided by each symbol's relative noise variance `scale`.
pub fn point_metrics(est: &[C64], points: &[C64], scale: &[f64]) -> Vec<f64> {
    let (n, m) = (est.len(), points.len());
    let mut d2 = vec![0.0; n * m];
    let mut low = vec![0.0; n];
    let mut total = 0.0;
    for i in 0..n {
        let mut best = f64::INFINITY;
        for k in 0..m {
            let dr = est[i].re - points[k].re;
            let di = est[i].im - points[k].im;
            let v = (dr * dr + di * di) / scale[i];
            d2[i * m + k] = v;
            if v < best {
                best = v;
            }
        }
        low[i] = best;
        total += best;
    }
    let mut var = if n > 0 { (total / n as f64).max(1e-12) } else { 1e-12 };
    for _ in 0..EM_STEPS {
        let mut acc = 0.0;
        for i in 0..n {
            let (mut ws, mut wd) = (0.0, 0.0);
            for k in 0..m {
                let w = (-(d2[i * m + k] - low[i]) / var).exp();
                ws += w;
                wd += w * d2[i * m + k];
            }
            acc += wd / ws;
        }
        let new = if n > 0 { (acc / n as f64).max(1e-12) } else { 1e-12 };
        if (new - var).abs() <= 1e-3 * var {
            var = new;
            break;
        }
        var = new;
    }
    d2.iter().map(|v| -v / var).collect()
}

/// One carrier's recovered symbols for [`carrier_llrs`]: the points, each one's relative noise
/// variance (1 if `None`) and whether it is usable (all if `None`).
pub struct Segment {
    pub est: Vec<C64>,
    pub scale: Option<Vec<f64>>,
    pub usable: Option<Vec<bool>>,
}

/// Bit LLRs for several carriers, each with its own variance fit: per carrier, `len x bits`
/// row-major.
pub fn carrier_llrs(segments: &[Segment], p: &LevelParams) -> Vec<Vec<f64>> {
    let m = p.points.len();
    segments
        .iter()
        .map(|s| {
            if s.est.is_empty() {
                return Vec::new();
            }
            let ones;
            let scale = match &s.scale {
                Some(v) => v.as_slice(),
                None => {
                    ones = vec![1.0; s.est.len()];
                    &ones
                }
            };
            let mut met = point_metrics(&s.est, &p.points, scale);
            if let Some(u) = &s.usable {
                for (i, &ok) in u.iter().enumerate() {
                    if !ok {
                        for v in &mut met[i * m..(i + 1) * m] {
                            *v = 0.0;
                        }
                    }
                }
            }
            bit_llrs(&met, m, p.bits)
        })
        .collect()
}

/// The sorted distinct values of integer positions and, per entry, its index among them.
pub fn unique_positions(pos: &[i64]) -> (Vec<i64>, Vec<usize>) {
    if pos.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let mut u = pos.to_vec();
    u.sort_unstable();
    u.dedup();
    let lo = u[0];
    let span = (u[u.len() - 1] - lo + 1) as usize;
    if span <= 64 * pos.len() + 4096 {
        let mut rank = vec![usize::MAX; span];
        for (i, &v) in u.iter().enumerate() {
            rank[(v - lo) as usize] = i;
        }
        let inv = pos.iter().map(|&v| rank[(v - lo) as usize]).collect();
        (u, inv)
    } else {
        let inv = pos.iter().map(|v| u.binary_search(v).unwrap()).collect();
        (u, inv)
    }
}

// --- FSK ---------------------------------------------------------------------------------

/// Per-symbol FFT power spectrum of one FSK frame's symbols, `[symbol][bin]` row-major.
fn fsk_powers(x: &[f64], start: usize, p: &LevelParams) -> Vec<f64> {
    let (n, nsym) = (p.sps(), p.fsk_symbols());
    let mut out = Vec::with_capacity(n * nsym);
    let mut buf = vec![Z0; n];
    for r in 0..nsym {
        for (b, &v) in buf.iter_mut().zip(x[start + r * n..start + (r + 1) * n].iter()) {
            *b = C64::new(v, 0.0);
        }
        fft_inplace(&mut buf);
        out.extend(buf.iter().map(|c| abs2(*c)));
    }
    out
}

/// The tone bin of every (data-region symbol, symbol value): `((hop[j] + spacing·v - base)
/// mod span) + base`, v the inverse-Gray image of the value. `[j][u]`.
pub fn fsk_tone_table(p: &LevelParams, symbol_map: &[[u8; 3]; 16]) -> Vec<Vec<i64>> {
    let m = 1usize << p.bits;
    let col = (p.bits as i64 - 2).rem_euclid(3) as usize;
    let v: Vec<i64> = (0..m).map(|u| symbol_map[u][col] as i64).collect();
    let (base, sp) = (p.base as i64, p.span as i64);
    (0..p.data_syms + p.fsk_pilots())
        .map(|j| v.iter().map(|&vv| (p.hop[j] + p.spacing as i64 * vv - base).rem_euclid(sp) + base).collect())
        .collect()
}

/// How well a burst at `start` fits this FSK level: (tone concentration, map validity).
pub fn fsk_fit(x: &[f64], start: i64, p: &LevelParams, symbol_map: &[[u8; 3]; 16]) -> (f64, f64) {
    let n = p.sps();
    let nsym = p.fsk_symbols();
    if start < 0 || start as usize + nsym * n > x.len() {
        return (0.0, 0.0);
    }
    let power = fsk_powers(x, start as usize, p);
    let mut tones = vec![0i64; nsym];
    let mut q = vec![0.0; nsym];
    for r in 0..nsym {
        let row = &power[r * n..(r + 1) * n];
        let band = &row[p.base..p.base + p.span];
        let mut a = 0;
        for j in 1..band.len() {
            if band[j] > band[a] {
                a = j;
            }
        }
        tones[r] = (p.base + a) as i64;
        q[r] = band[a] / (pairwise(row) + 1e-30);
    }
    let conc = mean(&q);
    let table = fsk_tone_table(p, symbol_map);
    let valid: Vec<f64> = (0..p.data_syms + p.fsk_pilots())
        .filter(|&j| p.pilot_flags[j] == 0)
        .map(|j| if table[j].contains(&tones[p.pre + j]) { 1.0 } else { 0.0 })
        .collect();
    (conc, mean(&valid))
}

/// [`fsk_fit`]'s concentration for many starts, each distinct symbol position transformed once.
pub fn fsk_conc_scan(x: &[f64], starts: &[i64], p: &LevelParams) -> Vec<f64> {
    let (n, nsym) = (p.sps(), p.fsk_symbols());
    let mut out = vec![0.0; starts.len()];
    let ok: Vec<bool> = starts.iter().map(|&s| s >= 0 && s as usize + nsym * n <= x.len()).collect();
    if !ok.iter().any(|&v| v) {
        return out;
    }
    let mut pos = Vec::new();
    for (i, &s) in starts.iter().enumerate() {
        if ok[i] {
            pos.extend((0..nsym).map(|k| s + (n * k) as i64));
        }
    }
    let (uniq, inv) = unique_positions(&pos);
    let conc = |buf: &mut Vec<C64>, u: i64| {
        for (b, &v) in buf.iter_mut().zip(x[u as usize..u as usize + n].iter()) {
            *b = C64::new(v, 0.0);
        }
        fft_inplace(buf);
        let pw: Vec<f64> = buf.iter().map(|c| abs2(*c)).collect();
        let mx = pw[p.base..p.base + p.span].iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        mx / (pairwise(&pw) + 1e-30)
    };
    let q: Vec<f64> = if crate::numeric::on_pool() && uniq.len() > 64 {
        use rayon::prelude::*;
        uniq.par_iter().with_min_len(32).map_init(|| vec![Z0; n], |buf, &u| conc(buf, u)).collect()
    } else {
        let mut buf = vec![Z0; n];
        uniq.iter().map(|&u| conc(&mut buf, u)).collect()
    };
    let mut row = 0;
    for (i, o) in out.iter_mut().enumerate() {
        if ok[i] {
            let vals: Vec<f64> = (0..nsym).map(|k| q[inv[row * nsym + k]]).collect();
            *o = mean(&vals);
            row += 1;
        }
    }
    out
}

/// One number for ranking FSK candidates: validity, with a floor on concentration.
pub fn fsk_score(x: &[f64], start: i64, p: &LevelParams, symbol_map: &[[u8; 3]; 16]) -> f64 {
    let (conc, valid) = fsk_fit(x, start, p, symbol_map);
    valid * 1.0f64.min(conc / 0.3)
}

/// Exponentially scaled modified Bessel function of order 0, `I0(z) exp(-|z|)`.
pub fn i0e(z: f64) -> f64 {
    let x = z.abs();
    if x <= 30.0 {
        // power series, all terms positive
        let q = x * x / 4.0;
        let (mut term, mut s, mut k) = (1.0f64, 1.0f64, 1.0f64);
        loop {
            term *= q / (k * k);
            s += term;
            if term < s * 1e-17 {
                break;
            }
            k += 1.0;
        }
        s * (-x).exp()
    } else {
        // asymptotic expansion: I0(x) e^-x ~ (2 pi x)^-1/2 sum_k ((2k-1)!!)^2 / (k! 8^k x^k)
        let mut term = 1.0f64;
        let mut s = 1.0f64;
        for k in 1..30 {
            let kf = k as f64;
            term *= (2.0 * kf - 1.0) * (2.0 * kf - 1.0) / (kf * 8.0 * x);
            s += term;
            if term.abs() < 1e-17 * s {
                break;
            }
        }
        s / (2.0 * PI * x).sqrt()
    }
}

/// Soft transmit bits of one FSK frame starting at `start`: the noncoherent log-likelihood
/// `log I0(2·A·|y|/N)` of each candidate tone, the amplitude A fitted over the frame.
pub fn fsk_soft(x: &[f64], start: i64, p: &LevelParams, symbol_map: &[[u8; 3]; 16]) -> Option<Vec<f64>> {
    let n = p.sps();
    if start < 0 || start as usize + p.fsk_symbols() * n > x.len() {
        return None;
    }
    let power = fsk_powers(x, start as usize, p);
    let tone = fsk_tone_table(p, symbol_map);
    let data: Vec<usize> =
        (0..p.data_syms + p.fsk_pilots()).filter(|&j| p.pilot_flags[j] == 0).take(p.data_syms).collect();
    let m = 1usize << p.bits;
    let rows = data.len();
    let mut cand = vec![0.0; rows * m];
    for (s, &j) in data.iter().enumerate() {
        let row = &power[(p.pre + j) * n..(p.pre + j + 1) * n];
        for u in 0..m {
            cand[s * m + u] = row[tone[j][u] as usize];
        }
    }
    let spare = p.span as i64 - m as i64;
    let mut noise = vec![0.0; rows];
    for (s, &j) in data.iter().enumerate() {
        let c = &cand[s * m..(s + 1) * m];
        noise[s] = if spare > 0 {
            let row = &power[(p.pre + j) * n..(p.pre + j + 1) * n];
            (pairwise(&row[p.base..p.base + p.span]) - pairwise(c)) / spare as f64
        } else {
            let mx = c.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
            (pairwise(c) - mx) / (m.max(2) - 1) as f64
        };
        noise[s] = noise[s].max(1e-20);
    }
    let excess: Vec<f64> = (0..rows)
        .map(|s| {
            let mx = cand[s * m..(s + 1) * m].iter().cloned().fold(f64::NEG_INFINITY, f64::max);
            (mx - noise[s]).max(0.0)
        })
        .collect();
    let sig = mean(&excess).max(1e-20);
    let met: Vec<f64> = (0..rows * m)
        .map(|i| {
            let z = 2.0 * (sig * cand[i]).sqrt() / noise[i / m];
            i0e(z).ln() + z
        })
        .collect();
    Some(bit_llrs(&met, m, p.bits))
}

// --- single-carrier PSK ---------------------------------------------------------------------

/// The single-carrier PSK transmit pulse of each 2300 Hz level that has one: (Hann window
/// length in samples, sinc cutoff in Hz).
pub fn psk_pulse_shape(p: &LevelParams) -> Option<(usize, f64)> {
    if p.mode_name() != "2300" {
        return None;
    }
    match p.level {
        5 | 6 => Some((144, 58.0)),
        7 => Some((368, 60.0)),
        8 => Some((384, 60.0)),
        9 => Some((384, 62.0)),
        _ => None,
    }
}

/// The level's transmit pulse at 12 kHz, unit DC gain, or None where it is not known.
pub fn psk_pulse(p: &LevelParams) -> Option<Vec<f64>> {
    let (window, cutoff) = psk_pulse_shape(p)?;
    let half = (window / 2) as i64;
    let h: Vec<f64> = (-half..=half)
        .map(|u| {
            let uf = u as f64;
            sinc(2.0 * cutoff * uf / RATE) * 0.5 * (1.0 + (2.0 * PI * uf / window as f64).cos())
        })
        .collect();
    let s = pairwise(&h);
    Some(h.iter().map(|v| v / s).collect())
}

fn psk_bandwidth(p: &LevelParams) -> f64 {
    if p.carriers < 2 {
        return PSK_FILTER_BW;
    }
    PSK_FILTER_BW.min((p.freqs[1] - p.freqs[0]) / 2.0)
}

fn baseband(x: &[f64], lo: usize, hi: usize, freq: f64, bw: f64, taps: usize) -> Vec<C64> {
    let z: Vec<C64> = (lo..hi).map(|n| x[n] * mixer(freq, n as f64, RATE)).collect();
    let w = hamming(taps);
    let h: Vec<f64> = (0..taps)
        .map(|i| {
            let m = (i as f64 - (taps - 1) as f64 / 2.0) / RATE;
            2.0 * bw / RATE * sinc(2.0 * bw * m) * w[i]
        })
        .collect();
    let s = pairwise(&h);
    let h: Vec<f64> = h.iter().map(|v| v / s).collect();
    convolve_same(&z, &h)
}

fn carrier_phasor(f: f64, lo: usize, hi: usize) -> Vec<C64> {
    static CACHE: OnceLock<Mutex<HashMap<u64, std::sync::Arc<Vec<C64>>>>> = OnceLock::new();
    let n = hi - lo;
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let run = {
        let mut c = cache.lock().unwrap();
        let e = c.get(&f.to_bits()).cloned();
        match e {
            Some(r) if r.len() >= n => r,
            _ => {
                let len = n.max(1 << 16);
                let r = std::sync::Arc::new((0..len).map(|i| mixer(f, i as f64, RATE)).collect::<Vec<_>>());
                c.insert(f.to_bits(), r.clone());
                r
            }
        }
    };
    let ph = mixer(f, lo as f64, RATE);
    run[..n].iter().map(|&v| v * ph).collect()
}

/// Every carrier of `p` over `x[lo..hi]` mixed down and filtered: matched to the transmit
/// pulse where it is known, else low-passed inside the carrier spacing.
pub fn psk_bands(x: &[f64], lo: usize, hi: usize, p: &LevelParams) -> Vec<Vec<C64>> {
    let nc = p.carriers.min(p.freqs.len());
    let pulse = psk_pulse(p);
    let bw = psk_bandwidth(p);
    let band = |c: usize| match &pulse {
        None => baseband(x, lo, hi, p.freqs[c], bw, 257),
        Some(h) => {
            let ph = carrier_phasor(p.freqs[c], lo, hi);
            let mixed: Vec<C64> = (lo..hi).zip(ph.iter()).map(|(n, &v)| x[n] * v).collect();
            convolve_same(&mixed, h)
        }
    };
    // one carrier per task on the current pool's threads when on one
    if crate::numeric::on_pool() && nc > 1 {
        use rayon::prelude::*;
        return (0..nc).into_par_iter().with_max_len(1).map(band).collect();
    }
    (0..nc).map(band).collect()
}

/// Score a range of burst alignments `offs` (offsets into the basebands) at once:
/// `|mean(u^M)|` of the descrambled differential unit phasors over the grid's columns 2..W,
/// averaged over the carriers; an offset left with fewer than half its columns scores 0.
pub fn psk_scan(bands: &[Vec<C64>], offs: &[i64], p: &LevelParams, scr: &[[C64; 13]]) -> Vec<f64> {
    let mut total = vec![0.0; offs.len()];
    if offs.is_empty() {
        return total;
    }
    // each carrier's terms (on the current pool's threads when on one), added in carrier order
    let each = |c: usize| psk_scan_carrier(&bands[c], c, offs, p, scr);
    let terms: Vec<Vec<Option<f64>>> = if crate::numeric::on_pool() && bands.len() > 1 {
        use rayon::prelude::*;
        (0..bands.len()).into_par_iter().with_max_len(1).map(each).collect()
    } else {
        (0..bands.len()).map(each).collect()
    };
    for t in terms {
        for (acc, v) in total.iter_mut().zip(t) {
            if let Some(v) = v {
                *acc += v;
            }
        }
    }
    total
}

/// Carrier `c`'s term of [`psk_scan`] at each offset (None: fewer than half its columns).
fn psk_scan_carrier(z: &[C64], c: usize, offs: &[i64], p: &LevelParams, scr: &[[C64; 13]]) -> Vec<Option<f64>> {
    let sps = p.sps() as i64;
    let cols: Vec<usize> = (2..p.width).collect();
    let ncol = cols.len();
    let half = (ncol / 2) as f64;
    let delays = p.delays();
    let mut total = vec![None; offs.len()];
    // few offsets: the sums taken directly; many: as FFT correlations (the same sums)
    let no = offs.len();
    let direct = no * ncol < 24 * sps as usize * (no / sps as usize + ncol);
    let n = z.len() as i64;
    let mut w = vec![Z0; ncol];
    let mut cw = vec![0.0; ncol];
    for (j, &k) in cols.iter().enumerate() {
        let ratio = cdiv(scr[k][c].conj(), scr[k - 1][c].conj());
        if finite(ratio) && ratio.norm() > 0.0 {
            w[j] = pow2k(cdivr(ratio, ratio.norm()).conj(), p.bits);
            cw[j] = 1.0;
        }
    }
    // the unit differential phasor raised to M, per sample, where usable
    let mut v = vec![Z0; z.len()];
    let mut b = vec![0.0; z.len()];
    for i in sps..(n - 1).max(sps) {
        let d = z[(i - sps) as usize];
        if d.re == 0.0 && d.im == 0.0 {
            continue;
        }
        let q = cdiv_direct(z[i as usize], d);
        if !finite(q) {
            continue;
        }
        let a = q.norm();
        if a < 1e-12 {
            continue;
        }
        v[i as usize] = pow2k(cdiv_direct(q, C64::new(a, 0.0)), p.bits);
        b[i as usize] = 1.0;
    }
    let first_col = cols[0] as i64;
    let bases: Vec<i64> = offs.iter().map(|o| o + delays[c] as i64 + first_col * sps).collect();
    if direct {
        for (&base, t) in bases.iter().zip(total.iter_mut()) {
            let (mut sr, mut si, mut k) = (0.0, 0.0, 0.0);
            for j in 0..ncol {
                let i = base + j as i64 * sps;
                if i < 0 || i >= n {
                    continue;
                }
                let g = v[i as usize];
                sr += w[j].re * g.re - w[j].im * g.im;
                si += w[j].re * g.im + w[j].im * g.re;
                k += cw[j] * b[i as usize];
            }
            if k >= half {
                *t = Some((sr * sr + si * si).sqrt() / k.max(1.0) / p.carriers as f64);
            }
        }
        return total;
    }
    // as correlations: per residue modulo sps, the samples on a grid of whole symbols,
    // S[r][q] = sum_j w_j V[r][q + j] and K[r][q] = sum_j cw_j B[r][q + j] by FFT
    let lo = *bases.iter().min().unwrap();
    let hi = *bases.iter().max().unwrap();
    let first = lo - lo.rem_euclid(sps);
    let span = ((hi - first) / sps) as usize + ncol + 1;
    let l = (span + ncol).next_power_of_two();
    let wc: Vec<C64> = w.iter().map(|x| x.conj()).collect();
    let fw: Vec<C64> = fft_n(&wc, l).into_iter().map(|x| x.conj()).collect();
    let cwc: Vec<C64> = cw.iter().map(|&x| C64::new(x, 0.0)).collect();
    let fc: Vec<C64> = fft_n(&cwc, l).into_iter().map(|x| x.conj()).collect();
    let mut srow: Vec<Vec<C64>> = Vec::with_capacity(sps as usize);
    let mut krow: Vec<Vec<C64>> = Vec::with_capacity(sps as usize);
    for r in 0..sps {
        let mut vg = vec![Z0; l];
        let mut bg = vec![Z0; l];
        for m in 0..span {
            let i = first + m as i64 * sps + r;
            if i >= 0 && i < n {
                vg[m] = v[i as usize];
                bg[m] = C64::new(b[i as usize], 0.0);
            }
        }
        fft_inplace(&mut vg);
        fft_inplace(&mut bg);
        for m in 0..l {
            vg[m] *= fw[m];
            bg[m] *= fc[m];
        }
        ifft_inplace(&mut vg);
        ifft_inplace(&mut bg);
        srow.push(vg);
        krow.push(bg);
    }
    for (&base, t) in bases.iter().zip(total.iter_mut()) {
        let r = (base - first).rem_euclid(sps) as usize;
        let q = ((base - first).div_euclid(sps)) as usize;
        let sv = srow[r][q];
        let k = krow[r][q].re.round_ties_even();
        if k >= half {
            *t = Some(sv.norm() / k.max(1.0) / p.carriers as f64);
        }
    }
    total
}

/// [`psk_scan`] at one offset.
pub fn psk_score(bands: &[Vec<C64>], off: i64, p: &LevelParams, scr: &[[C64; 13]]) -> f64 {
    psk_scan(bands, &[off], p, scr)[0]
}

/// Soft transmit bits of one single-carrier PSK frame whose grid column 0 is at `off` in the
/// basebands.
pub fn psk_soft(bands: &[Vec<C64>], off: i64, p: &LevelParams, scr: &[[C64; 13]]) -> Vec<f64> {
    let sps = p.sps() as i64;
    let delays = p.delays();
    let mut segments = Vec::with_capacity(bands.len());
    for (c, z) in bands.iter().enumerate() {
        let mut es = Vec::new();
        let mut inv = Vec::new();
        for &k in p.data_columns(c) {
            let i = k as i64 * sps + off + delays[c] as i64;
            if !(i + 1 < z.len() as i64 && i - sps >= 0) {
                continue;
            }
            let (zi, zp) = (z[i as usize], z[(i - sps) as usize]);
            let ratio = cdiv(scr[k][c].conj(), scr[k - 1][c].conj());
            let e = finite_or_clamped(cdiv(cdiv(zi, zp), ratio));
            es.push(cdivr(e, e.norm().max(1e-12)));
            inv.push(1.0 / abs2(zi) + 1.0 / abs2(zp));
        }
        let mut scale = None;
        if PSK_AMP_WEIGHT {
            let fin: Vec<f64> = inv.iter().copied().filter(|v| v.is_finite()).collect();
            let med = if fin.is_empty() { 0.0 } else { median(&fin) };
            if med > 0.0 {
                scale = Some(inv.iter().map(|&v| if v.is_finite() { v / med } else { 1e6 }).collect());
            }
        }
        segments.push(Segment { est: es, scale, usable: None });
    }
    let mut out = vec![0.0; p.data_syms * p.bits];
    for (c, rows) in carrier_llrs(&segments, p).into_iter().enumerate() {
        let first = c * p.per_carrier() * p.bits;
        out[first..first + rows.len()].copy_from_slice(&rows);
    }
    out
}

/// Each part with NaN as 0 and an infinity as the largest finite value of its sign.
fn finite_or_clamped(z: C64) -> C64 {
    let f = |v: f64| {
        if v.is_nan() {
            0.0
        } else if v == f64::INFINITY {
            f64::MAX
        } else if v == f64::NEG_INFINITY {
            f64::MIN
        } else {
            v
        }
    };
    C64::new(f(z.re), f(z.im))
}

// --- OFDM ---------------------------------------------------------------------------------

/// The frame's grid cells as received, `[column][carrier]`: FFT `sps` every `period` samples
/// from `start` (grid column 0's symbol period), the carriers' rows, divided by `sps`.
pub fn ofdm_cells(z: &[C64], start: i64, p: &LevelParams, ncols: Option<usize>) -> Option<Vec<Vec<C64>>> {
    let cols = ncols.map_or(p.width, |c| c.min(p.width));
    let nf = p.sps();
    if start < 0 || start as usize + (cols - 1) * p.period() + nf > z.len() {
        return None;
    }
    let mut buf = vec![Z0; nf];
    Some(
        (0..cols)
            .map(|c| {
                let s = start as usize + p.period() * c;
                buf.copy_from_slice(&z[s..s + nf]);
                fft_inplace(&mut buf);
                p.rows.iter().map(|&r| cdivr(buf[r], nf as f64)).collect()
            })
            .collect(),
    )
}

/// Recovered constellation points `[carrier][column]` and which are usable: differential
/// along the columns for the PSK levels, against a fitted pilot-comb gain for the QAM ones.
pub fn ofdm_est(
    cells: &[Vec<C64>],
    p: &LevelParams,
    scr: &[&[C64]],
    comb: Option<&[&[C64]]>,
) -> (Vec<Vec<C64>>, Vec<Vec<bool>>) {
    let ncol = cells.len();
    let nc = p.carriers;
    let mut est = vec![vec![Z0; ncol]; nc];
    let mut ok = vec![vec![false; ncol]; nc];
    if p.bits >= 4 {
        let comb = comb.expect("QAM levels need the comb");
        for k in 0..nc {
            let mut gain = vec![C64::new(1.0, 0.0); ncol];
            let cols: Vec<usize> =
                p.comb_columns(k).into_iter().filter(|&c| c < ncol && comb[k][c].norm() > 1e-9).collect();
            if !cols.is_empty() {
                let mut gc = Vec::new();
                let mut gv = Vec::new();
                for &c in &cols {
                    let g = cdiv(cells[c][k], comb[k][c]);
                    if finite(g) && g.norm() > 1e-12 {
                        gc.push(c);
                        gv.push(g);
                    }
                }
                if gc.len() == 1 {
                    gain = vec![gv[0]; ncol];
                } else if gc.len() > 1 {
                    let us: Vec<C64> = (1..gv.len())
                        .map(|i| {
                            let d = gv[i] * gv[i - 1].conj();
                            let unit = cdivr(d, d.norm().max(1e-30));
                            let steps = ((gc[i] - gc[i - 1]) as f64).max(1.0);
                            cpow_real(unit, 1.0 / steps)
                        })
                        .collect();
                    let slope = angle(cmean(&us));
                    let der: Vec<C64> = gc
                        .iter()
                        .zip(gv.iter())
                        .map(|(&c, &g)| g * C64::new(0.0, -slope * c as f64).exp())
                        .collect();
                    let a = cmean(&der);
                    for (c, gn) in gain.iter_mut().enumerate() {
                        *gn = a * C64::new(0.0, slope * c as f64).exp();
                    }
                }
            }
            for c in 0..ncol {
                let e = cdiv(cdiv(cells[c][k], gain[c]), scr[k][c]);
                let good = finite(e) && finite(scr[k][c]);
                ok[k][c] = good;
                est[k][c] = if good { e } else { Z0 };
            }
        }
    } else {
        for k in 0..nc {
            for c in 0..ncol {
                let pc = (c + ncol - 1) % ncol;
                let e = cdiv(cdiv(cells[c][k], cells[pc][k]) * scr[k][pc], scr[k][c]);
                let good = finite(e) && finite(scr[k][c]) && finite(scr[k][pc]);
                ok[k][c] = good;
                est[k][c] = if good { e } else { Z0 };
            }
        }
    }
    (est, ok)
}

/// [`ofdm_scan`] at one grid start.
pub fn ofdm_score(z: &[C64], start: i64, p: &LevelParams, scr: &[&[C64]], comb: Option<&[&[C64]]>) -> f64 {
    ofdm_scan(z, &[start], p, scr, comb, 40)[0]
}

/// How well grid starts `starts` fit this OFDM level, over the first `ncols` columns: the
/// consistency of the pilot comb's phase advance (QAM), or `|mean(u^M)|` of the descrambled
/// differential data cells (PSK, at least 100 of them).
pub fn ofdm_scan(
    z: &[C64],
    starts: &[i64],
    p: &LevelParams,
    scr: &[&[C64]],
    comb: Option<&[&[C64]]>,
    ncols: usize,
) -> Vec<f64> {
    let mut out = vec![0.0; starts.len()];
    let cols = ncols.min(p.width);
    let nf = p.sps();
    let per = p.period();
    let fits: Vec<bool> =
        starts.iter().map(|&s| s >= 0 && s as usize + (cols - 1) * per + nf <= z.len()).collect();
    if !fits.iter().any(|&v| v) {
        return out;
    }
    let st: Vec<i64> = starts.iter().zip(fits.iter()).filter(|(_, f)| **f).map(|(s, _)| *s).collect();
    let pos: Vec<i64> = st.iter().flat_map(|&s| (0..cols).map(move |c| s + (per * c) as i64)).collect();
    let (uniq, inv) = unique_positions(&pos);
    let mut buf = vec![Z0; nf];
    let spec: Vec<Vec<C64>> = uniq
        .iter()
        .map(|&u| {
            buf.copy_from_slice(&z[u as usize..u as usize + nf]);
            fft_inplace(&mut buf);
            p.rows.iter().map(|&r| cdivr(buf[r], nf as f64)).collect()
        })
        .collect();
    let cell = |i: usize, c: usize, k: usize| spec[inv[i * cols + c]][k];
    let ncol = cols;
    let mut res = vec![0.0; st.len()];
    if p.bits >= 4 {
        let comb = comb.expect("QAM levels need the comb");
        let mut total = vec![0.0; st.len()];
        let mut used = vec![0.0f64; st.len()];
        for k in 0..p.carriers {
            let cc: Vec<usize> =
                p.comb_columns(k).into_iter().filter(|&c| c < ncol && comb[k][c].norm() > 1e-9).collect();
            if cc.len() < 3 {
                continue;
            }
            for i in 0..st.len() {
                let q: Vec<C64> = cc.iter().map(|&c| cdiv(cell(i, c, k), comb[k][c])).collect();
                let good: Vec<C64> = q.iter().copied().filter(|&v| finite(v) && v.norm() > 1e-12).collect();
                if good.len() < 3 {
                    continue;
                }
                let u: Vec<C64> = good.iter().map(|&v| cdivr(v, v.norm())).collect();
                let prods: Vec<C64> = (1..u.len()).map(|j| u[j] * u[j - 1].conj()).collect();
                total[i] += cmean(&prods).norm();
                used[i] += 1.0;
            }
        }
        for i in 0..st.len() {
            res[i] = if used[i] >= 8.0 { total[i] / used[i].max(1.0) } else { 0.0 };
        }
    } else {
        let m = p.points.len();
        let mut usem = vec![vec![false; p.carriers]; ncol];
        for k in 0..p.carriers {
            for &c in p.data_columns(k) {
                if c < ncol {
                    usem[c][k] = true;
                }
            }
        }
        for i in 0..st.len() {
            let mut us = Vec::new();
            for c in 0..ncol {
                let pc = (c + ncol - 1) % ncol;
                for k in 0..p.carriers {
                    if !usem[c][k] {
                        continue;
                    }
                    let (sc, sp) = (scr[k][c], scr[k][pc]);
                    let e = cdiv(cell(i, c, k), cell(i, pc, k)) * cdiv(sp, sc);
                    if finite(e) && finite(sc) && finite(sp) && e.norm() > 1e-12 {
                        us.push(cpow_int(cdivr(e, e.norm()), m));
                    }
                }
            }
            let n = us.len();
            res[i] = if n >= 100 { pairwise(&us).norm() / n.max(1) as f64 } else { 0.0 };
        }
    }
    let mut j = 0;
    for (o, &f) in out.iter_mut().zip(fits.iter()) {
        if f {
            *o = res[j];
            j += 1;
        }
    }
    out
}

/// Soft transmit bits of one OFDM frame whose grid column 0 starts at `start`.
pub fn ofdm_soft(
    z: &[C64],
    start: i64,
    p: &LevelParams,
    scr: &[&[C64]],
    comb: Option<&[&[C64]]>,
) -> Option<Vec<f64>> {
    let cells = ofdm_cells(z, start, p, None)?;
    let ncol = cells.len();
    let nc = p.carriers;
    let (est, ok) = ofdm_est(&cells, p, scr, comb);
    // per column: the mean distance to the nearest point over its usable cells
    let mut colpow = vec![0.0; ncol];
    let mut used = vec![0usize; ncol];
    for c in 0..ncol {
        let mut acc = 0.0;
        for k in 0..nc {
            let d = p.points.iter().map(|&pt| abs2(est[k][c] - pt)).fold(f64::INFINITY, f64::min);
            if ok[k][c] {
                acc += d;
                used[c] += 1;
            } else {
                acc += d * 0.0;
            }
        }
        colpow[c] = if used[c] > 0 { acc / used[c].max(1) as f64 } else { 0.0 };
    }
    let live: Vec<f64> = (0..ncol).filter(|&c| used[c] > 0).map(|c| colpow[c]).collect();
    let med = if live.is_empty() { 0.0 } else { median(&live) };
    let colscale: Vec<f64> =
        if med > 0.0 { colpow.iter().map(|&v| (v / med).max(1.0)).collect() } else { vec![1.0; ncol] };
    let mut cellscale = vec![vec![1.0; ncol]; nc];
    if p.bits < 4 && OFDM_CELL_WEIGHT {
        let mut inv = vec![vec![f64::NAN; ncol]; nc];
        let mut okv = Vec::new();
        for k in 0..nc {
            for c in 0..ncol {
                let pc = (c + ncol - 1) % ncol;
                let v = 1.0 / abs2(cells[c][k]) + 1.0 / abs2(cells[pc][k]);
                inv[k][c] = if v.is_finite() { v } else { f64::NAN };
                if ok[k][c] {
                    okv.push(inv[k][c]);
                }
            }
        }
        let med = if okv.is_empty() { f64::NAN } else { median_skip_nan(&okv) };
        if med.is_finite() && med > 0.0 {
            for k in 0..nc {
                for c in 0..ncol {
                    cellscale[k][c] = if inv[k][c].is_finite() { inv[k][c] / med } else { 1.0 };
                }
            }
        }
    }
    let segments: Vec<Segment> = (0..nc)
        .map(|k| {
            let cols = p.data_columns(k);
            Segment {
                est: cols.iter().map(|&c| est[k][c]).collect(),
                scale: Some(cols.iter().map(|&c| colscale[c] * cellscale[k][c]).collect()),
                usable: Some(cols.iter().map(|&c| ok[k][c]).collect()),
            }
        })
        .collect();
    let mut out = vec![0.0; p.data_syms * p.bits];
    for (k, rows) in carrier_llrs(&segments, p).into_iter().enumerate() {
        let first = k * p.per_carrier() * p.bits;
        out[first..first + rows.len()].copy_from_slice(&rows);
    }
    Some(out)
}

/// Where grid column 0 begins, given the detected start of an OFDM burst.
pub fn ofdm_frame_start(burst_start: i64, p: &LevelParams) -> i64 {
    burst_start + ((p.pre as i64) - 1) * p.period() as i64
}

/// Frame length of a level in 12 kHz samples, as the receiver's length windows measure it.
pub fn frame_len(p: &LevelParams) -> usize {
    match p.family {
        Family::Fsk => p.fsk_symbols() * p.sps(),
        Family::Psk => p.frame_symbols() * p.sps(),
        Family::Ofdm => p.frame_symbols() * p.period(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bessel() {
        // known values of I0(x) exp(-|x|)
        let want = [
            (1.0, 0.46575960759364043),
            (10.0, 0.1278333371634286),
            (29.9, 0.07326921904600191),
            (30.1, 0.07302329413106094),
            (50.0, 0.056561626647454184),
            (1000.0, 0.012617240455891257),
        ];
        for (x, w) in want {
            assert!((i0e(x) - w).abs() < 1e-14 * w, "{x}: {} vs {w}", i0e(x));
        }
    }

    #[test]
    fn unique() {
        let (u, inv) = unique_positions(&[5, 3, 5, 9, 3]);
        assert_eq!(u, vec![3, 5, 9]);
        assert_eq!(inv, vec![1, 0, 1, 2, 0]);
    }
}
