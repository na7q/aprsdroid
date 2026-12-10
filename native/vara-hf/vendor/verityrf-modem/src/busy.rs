//! The HF channel-busy detector: a signal that stands out of the spectrum of the mode's
//! passband, block after block, as VARA HF's idle receiver decides it.
//!
//! The input is cut into blocks of one control symbol (2048 samples at 48 kHz, 42.7 ms) and
//! each block's power spectrum taken (23.4375 Hz bins, no window). A block is a hit when the
//! strongest bin of the mode's passband ([`band`]) is more than [`RATIO`] times the passband's
//! N-th weakest bin: a carrier, voice, a data signal or any other station's transmission
//! stands that far out of what is left of the passband, the receiver's noise, static crashes,
//! a level step or the AGC's pumping do not (they raise every bin alike). BUSY goes on at a
//! hit and off [`HOLD`] blocks after the last one. Blocks of the station's own transmissions
//! (and the receiver's recovery after them) are never hits.
//!
//! The noise floor need not be flat: an FM receiver's open-squelch hiss on a data port falls
//! ~16 dB across the passband, enough to put its strongest bin over the ratio in about one
//! block in five. Each bin is first taken relative to the noise's shape there: a quadratic in
//! log power across the passband fitted to each bin's mean over the blocks that were not hits
//! (an average over about [`SHAPE_BLOCKS`] blocks, used from [`SHAPE_WARM`] blocks on; before
//! that, and on a flat floor, the test is as above). Receivers' noise floors are smooth across
//! the passband (filter edges, FM de-emphasis) and the curve follows them; another station's
//! signal is a bump the curve does not follow, so a signal heard in only some blocks is not
//! learnt as noise.
use crate::tx::RATE;
use rustfft::{num_complex::Complex64, Fft, FftPlanner};
use std::sync::Arc;

/// Samples per block at 48 kHz (one control symbol).
pub const BLOCK: usize = 2048;
/// The strongest bin over the N-th weakest for a hit (24.3 dB).
pub const RATIO: f64 = 270.0;
/// Blocks BUSY stays on after the last hit (1.45 s).
pub const HOLD: usize = 34;
/// The noise shape's averaging length, blocks (2.7 s).
pub const SHAPE_BLOCKS: usize = 64;
/// Blocks of noise before its shape is used (1.4 s).
pub const SHAPE_WARM: usize = 32;

/// The passband's bins (first, last) and which weakest bin is the reference (N, from 1).
pub fn band(bw: u32) -> (usize, usize, usize) {
    match bw {
        500 => (54, 74, 4),
        2750 => (16, 112, 17),
        _ => (21, 107, 14),
    }
}

/// The power of the passband's bins of one block (`BLOCK` samples, 48 kHz) in mode `bw`.
fn passband(fft: &Arc<dyn Fft<f64>>, x: &[f64], bw: u32) -> Vec<f64> {
    let (lo, hi, _) = band(bw);
    let mut buf: Vec<Complex64> = x.iter().map(|&v| Complex64::new(v, 0.0)).collect();
    fft.process(&mut buf);
    buf[lo..=hi].iter().map(|c| c.norm_sqr()).collect()
}

/// The strongest of the passband's bins `p` (each relative to the noise there, or as they
/// are) over the N-th weakest in mode `bw` (0: no power).
fn ratio_of(mut p: Vec<f64>, bw: u32) -> f64 {
    let (_, _, n) = band(bw);
    let top = p.iter().cloned().fold(0.0, f64::max);
    let (_, nth, _) = p.select_nth_unstable_by(n - 1, |a, b| a.total_cmp(b));
    if top > 0.0 { top / nth.max(f64::MIN_POSITIVE) } else { 0.0 }
}

/// Whether one block (`BLOCK` samples, 48 kHz) is a hit in mode `bw`, on a flat noise floor.
pub fn is_hit(fft: &Arc<dyn Fft<f64>>, x: &[f64], bw: u32) -> bool {
    ratio_of(passband(fft, x, bw), bw) > RATIO
}

/// The busy state of the input, block by block.
pub struct SpectralBusy {
    bw: u32,
    fft: Arc<dyn Fft<f64>>,
    /// The next block's first sample (48 kHz stream index).
    pos: Option<i64>,
    /// Blocks left until BUSY goes off.
    hold: usize,
    on: bool,
    /// The noise's mean power per passband bin over the blocks that were not hits, how many
    /// blocks it has seen, and the smooth curve fitted to it (empty: none yet).
    shape: Vec<f64>,
    shaped: usize,
    curve: Vec<f64>,
}

impl SpectralBusy {
    pub fn new(bw: u32) -> SpectralBusy {
        SpectralBusy { bw, fft: FftPlanner::new().plan_fft_forward(BLOCK), pos: None, hold: 0, on: false,
                       shape: Vec::new(), shaped: 0, curve: Vec::new() }
    }

    /// The mode whose passband is looked at from now on (its noise shape learnt again).
    pub fn set_bw(&mut self, bw: u32) {
        if bw != self.bw {
            self.shape.clear();
            self.curve.clear();
            self.shaped = 0;
        }
        self.bw = bw;
    }

    /// Whether one block is a hit, its bins taken relative to the noise's curve once it is
    /// known; a block that is not a hit goes into the shape.
    fn block_hit(&mut self, x: &[f64]) -> bool {
        let p = passband(&self.fft, x, self.bw);
        let rel = if self.shaped >= SHAPE_WARM && self.curve.len() == p.len() {
            p.iter().zip(&self.curve).map(|(v, s)| v / s).collect()
        } else {
            p.clone()
        };
        let r = ratio_of(rel, self.bw);
        if r > 0.0 && r <= RATIO {
            if self.shape.len() != p.len() {
                self.shape = p;
            } else {
                let a = 1.0 / (self.shaped + 1).min(SHAPE_BLOCKS) as f64;
                for (s, v) in self.shape.iter_mut().zip(&p) {
                    *s += a * (v - *s);
                }
            }
            self.shaped += 1;
            if self.shaped >= SHAPE_WARM {
                self.curve = smooth(&self.shape);
            }
        }
        r > RATIO
    }

    pub fn is_on(&self) -> bool {
        self.on
    }

    /// Look at the blocks that are in (`n` samples; `audio(a, b)` gives samples `a..b`,
    /// `own(a, b)` whether any of them is the station's own transmission or its guard), from
    /// where the last call stopped (no further back than `back` samples): Some(state) when
    /// BUSY changed.
    pub fn update(&mut self, n: i64, back: i64, audio: &dyn Fn(i64, i64) -> Vec<f64>, own: &dyn Fn(i64, i64) -> bool) -> Option<bool> {
        let b = BLOCK as i64;
        let mut pos = self.pos.unwrap_or(n - n.rem_euclid(b)).max(n - back);
        let was = self.on;
        while pos + b <= n {
            let hit = !own(pos, pos + b) && self.block_hit(&audio(pos, pos + b));
            if hit {
                self.hold = HOLD;
                self.on = true;
            } else if self.hold > 0 {
                self.hold -= 1;
                if self.hold == 0 {
                    self.on = false;
                }
            }
            pos += b;
        }
        self.pos = Some(pos);
        (self.on != was).then_some(self.on)
    }
}

/// The least-squares quadratic in log power through `p` (all > 0), as power per bin; empty
/// when `p` has a bin without power.
fn smooth(p: &[f64]) -> Vec<f64> {
    if p.len() < 3 || p.iter().any(|&v| !(v > 0.0)) {
        return Vec::new();
    }
    let m = (p.len() - 1) as f64 / 2.0;
    let xs: Vec<f64> = (0..p.len()).map(|i| (i as f64 - m) / m.max(1.0)).collect();
    let ys: Vec<f64> = p.iter().map(|v| v.ln()).collect();
    // normal equations for y = c0 + c1 x + c2 x^2
    let mut a = [[0.0f64; 4]; 3];
    for (&x, &y) in xs.iter().zip(&ys) {
        let v = [1.0, x, x * x];
        for r in 0..3 {
            for c in 0..3 {
                a[r][c] += v[r] * v[c];
            }
            a[r][3] += v[r] * y;
        }
    }
    for c in 0..3 {
        let piv = (c..3).max_by(|&i, &j| a[i][c].abs().total_cmp(&a[j][c].abs())).unwrap();
        a.swap(c, piv);
        if a[c][c].abs() < 1e-12 {
            return Vec::new();
        }
        for r in 0..3 {
            if r != c {
                let f = a[r][c] / a[c][c];
                for k in c..4 {
                    a[r][k] -= f * a[c][k];
                }
            }
        }
    }
    let k: Vec<f64> = (0..3).map(|i| a[i][3] / a[i][i]).collect();
    xs.iter().map(|&x| (k[0] + k[1] * x + k[2] * x * x).exp()).collect()
}

/// Seconds of one block.
pub fn block_secs() -> f64 {
    BLOCK as f64 / RATE as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(n: usize, rms: f64, seed: &mut u64) -> Vec<f64> {
        (0..n)
            .map(|_| {
                *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                ((*seed >> 11) as f64 / (1u64 << 53) as f64 - 0.5) * 2.0 * 3f64.sqrt() * rms
            })
            .collect()
    }

    fn tone(x: &mut [f64], f: f64, rms: f64) {
        for (i, v) in x.iter_mut().enumerate() {
            *v += rms * 2f64.sqrt() * (2.0 * std::f64::consts::PI * f * i as f64 / RATE as f64).sin();
        }
    }

    /// (busy seconds, ON transitions) of `x` from a fresh detector.
    fn run(x: &[f64], bw: u32) -> (f64, usize) {
        let mut d = SpectralBusy::new(bw);
        let (mut busy, mut ons) = (0usize, 0usize);
        let audio = |a: i64, b: i64| x[a as usize..b as usize].to_vec();
        let mut n = 0i64;
        while n + 4800 <= x.len() as i64 {
            n += 4800;
            let before = d.pos.unwrap_or(0);
            let ch = d.update(n, i64::MAX, &audio, &|_, _| false);
            if ch == Some(true) {
                ons += 1;
            }
            let blocks = (d.pos.unwrap() - before) / BLOCK as i64;
            if d.on {
                busy += blocks as usize;
            }
        }
        (busy as f64 * block_secs(), ons)
    }

    #[test]
    fn noise_steps_and_impulses_are_not_busy() {
        // the receiver's noise, then 10 dB more of it (a level step, the AGC, the band
        // opening), then static crashes 30 dB over it
        let mut seed = 3;
        let mut x = noise(48000 * 5, 0.003, &mut seed);
        x.extend(noise(48000 * 5, 0.0095, &mut seed));
        let mut c = noise(48000 * 5, 0.003, &mut seed);
        for k in 0..10 {
            let s = 20000 + k * 21000;
            for v in c[s..s + 240].iter_mut() {
                *v *= 31.6;
            }
        }
        x.extend(c);
        for bw in [500, 2300, 2750] {
            assert_eq!(run(&x, bw), (0.0, 0), "{bw}");
        }
    }

    #[test]
    fn a_carrier_or_a_signal_in_the_passband_is_busy() {
        // a carrier at the noise's power (in 2850 Hz) in the middle of the passband: busy
        // from its start to 1.45 s after its end; the same carrier outside the passband
        // (300 Hz) is not
        let mut seed = 9;
        for (f, want) in [(1500.0, true), (300.0, false)] {
            let mut x = noise(48000 * 8, 0.003, &mut seed);
            let mut sig = vec![0.0; 48000 * 2];
            tone(&mut sig, f, 0.003);
            for (v, s) in x[48000 * 2..48000 * 4].iter_mut().zip(&sig) {
                *v += s;
            }
            let (secs, ons) = run(&x, 2300);
            if want {
                assert_eq!(ons, 1, "{f}");
                assert!((secs - (2.0 + HOLD as f64 * block_secs())).abs() < 0.15, "{f}: {secs}");
            } else {
                assert_eq!((secs, ons), (0.0, 0), "{f}");
            }
        }
    }

    /// White noise through two one-pole low-passes (about 12 dB an octave down above ~760 Hz):
    /// a noise floor that falls across the passband, as an FM receiver's open-squelch hiss.
    fn sloped(n: usize, rms: f64, seed: &mut u64) -> Vec<f64> {
        let (mut y, mut z) = (0.0, 0.0);
        noise(n, rms, seed).into_iter().map(|v| { y = 0.9 * y + v; z = 0.9 * z + y; z }).collect()
    }

    #[test]
    fn a_sloped_noise_floor_is_not_busy_once_learnt() {
        let mut seed = 5;
        let x = sloped(48000 * 12, 0.003, &mut seed);
        // the flat test takes this noise for a signal in some blocks
        let fft = FftPlanner::new().plan_fft_forward(BLOCK);
        let flat = x.chunks_exact(BLOCK).filter(|b| is_hit(&fft, b, 2300)).count();
        assert!(flat > 10, "flat hits {flat}");
        // learnt: busy only at the start, off by 6 s and not again
        let mut d = SpectralBusy::new(2300);
        let audio = |a: i64, b: i64| x[a as usize..b as usize].to_vec();
        d.update(0, i64::MAX, &audio, &|_, _| false);
        let mut ons = 0;
        let mut n = 0;
        while n + 4800 <= x.len() as i64 {
            n += 4800;
            if d.update(n, i64::MAX, &audio, &|_, _| false) == Some(true) && n > 48000 * 4 {
                ons += 1;
            }
            if n > 48000 * 6 {
                assert!(!d.is_on(), "busy at {:.1} s", n as f64 / 48000.0);
            }
        }
        assert_eq!(ons, 0, "busy again after the first 4 s");
        // a carrier in it, where the floor is low and where it is high: busy
        for f in [1500.0, 2400.0] {
            let mut y = x.clone();
            let mut sig = vec![0.0; 48000 * 2];
            let rms = (x.iter().map(|v| v * v).sum::<f64>() / x.len() as f64).sqrt();
            tone(&mut sig, f, rms);
            for (v, s) in y[48000 * 8..48000 * 10].iter_mut().zip(&sig) {
                *v += s;
            }
            let (secs, ons) = run(&y, 2300);
            assert!(ons >= 1 && secs >= 2.0, "{f}: {secs} s, {ons} on");
        }
    }

    #[test]
    fn own_blocks_are_not_hits() {
        let mut seed = 2;
        let mut x = noise(48000 * 4, 0.003, &mut seed);
        tone(&mut x, 1500.0, 0.03);
        let mut d = SpectralBusy::new(2300);
        let audio = |a: i64, b: i64| x[a as usize..b as usize].to_vec();
        assert_eq!(d.update(x.len() as i64, i64::MAX, &audio, &|_, _| true), None);
        assert!(!d.is_on());
    }
}
